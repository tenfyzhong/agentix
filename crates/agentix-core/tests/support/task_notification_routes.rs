use super::*;
use agentix_task::{Service, WriteOptions};
use serde_json::json;

const ORIGINAL_SESSION: &str = "thr_original";
const FOLLOWUP_SESSION: &str = "thr_followup";
const EVENT_SESSION: &str = "thr_event";

#[tokio::test]
async fn task_and_job_updates_prefer_a_matching_topic_over_the_live_parent_chat() {
    for (command, expected_body) in [
        ("task.wait", "**Task:** Implement task board"),
        ("task.done", "**Job:** Task board"),
    ] {
        for topic_session in [None, Some("thr_b"), Some("thr_a")] {
            let (_directory, service, task) = task_fixture().await;
            let state = SqliteState::in_memory().await.unwrap();
            let parent = feishu("oc_group");
            let topic = parent.with_topic_root("om_existing");
            state
                .save_conversation_owner(&parent, "owner")
                .await
                .unwrap();
            state
                .attach(&parent, &SessionId::new("thr_a"))
                .await
                .unwrap();
            if let Some(session) = topic_session {
                state
                    .save_session_topic(&parent, &SessionId::new(session), "om_existing")
                    .await
                    .unwrap();
            }
            let channel = feishu_channel();
            let engine = task_engine(&state, &channel, &service);
            assert_eq!(engine.restore_bindings().await.unwrap(), 1);

            ignore_previous_task_events(&state, &service).await;
            service
                .execute(
                    json!({"command": command, "task": task, "reason": "Ready for review"}),
                    task_write_options(&service, &task).await,
                )
                .await
                .unwrap();
            refresh_and_deliver_tasks(&engine).await.unwrap();

            let destination = if topic_session == Some("thr_a") {
                topic
            } else {
                parent
            };
            assert_task_update(&channel, &[destination], expected_body, "Parser cleanup");
        }
    }
}

#[tokio::test]
async fn task_update_prefers_the_events_persisted_topic_over_job_sessions_and_dm() {
    let (directory, service, task) = task_fixture_in_session(Some(ORIGINAL_SESSION)).await;
    let job = prepare_followup(&service, &task).await;
    let path = directory.path().join("session-topics.sqlite3");
    let stored = SqliteState::open(&path).await.unwrap();
    let parent = feishu("oc_group");
    let original = map_topic(&stored, &parent, ORIGINAL_SESSION, "om_original").await;
    let followup = map_topic(&stored, &parent, FOLLOWUP_SESSION, "om_followup").await;
    let event = map_topic(&stored, &parent, EVENT_SESSION, "om_event").await;
    stored
        .update_topic_lifecycle(&SessionId::new(EVENT_SESSION), true)
        .await
        .unwrap();
    drop(stored);
    let state = SqliteState::open(&path).await.unwrap();
    let channel = feishu_channel();
    let engine = task_engine(&state, &channel, &service);
    assert_eq!(engine.restore_bindings().await.unwrap(), 0);
    let dm = feishu("oc_direct");
    observe_chat(&engine, &dm, "owner", true).await;
    assert!(state.topic_exited(&parent, "om_event").await.unwrap());

    ignore_previous_task_events(&state, &service).await;
    reject_job(&service, &job, EVENT_SESSION, "Review from event session").await;
    refresh_and_deliver_tasks(&engine).await.unwrap();

    assert_task_update(
        &channel,
        &[event],
        "Review from event session",
        "Event session",
    );
    assert_eq!(state.current_session(&original).await.unwrap(), None);
    assert_eq!(state.current_session(&followup).await.unwrap(), None);
}

#[tokio::test]
async fn task_update_falls_back_to_followup_then_original_job_topic() {
    for followup_available in [true, false] {
        let (_directory, service, task) = task_fixture_in_session(Some(ORIGINAL_SESSION)).await;
        let job = prepare_followup(&service, &task).await;
        let state = SqliteState::in_memory().await.unwrap();
        let parent = feishu("oc_group");
        let original = map_topic(&state, &parent, ORIGINAL_SESSION, "om_original").await;
        let expected = if followup_available {
            map_topic(&state, &parent, FOLLOWUP_SESSION, "om_followup").await
        } else {
            original
        };
        let channel = feishu_channel();
        let engine = task_engine(&state, &channel, &service);
        observe_chat(&engine, &feishu("oc_direct"), "owner", true).await;

        ignore_previous_task_events(&state, &service).await;
        reject_job(
            &service,
            &job,
            "thr_missing_route",
            "Review without an event route",
        )
        .await;
        refresh_and_deliver_tasks(&engine).await.unwrap();

        assert_task_update(
            &channel,
            &[expected],
            "Review without an event route",
            if followup_available {
                "Followup"
            } else {
                "Original"
            },
        );
        assert_eq!(
            state
                .session_topic(&parent, &SessionId::new("thr_missing_route"))
                .await
                .unwrap(),
            None
        );
    }
}

#[tokio::test]
async fn task_update_with_no_event_session_uses_original_job_topic() {
    let (_directory, service, _) = task_fixture().await;
    let project = &service.store().snapshot().await.unwrap().projects[0].id;
    let job = service
        .execute(
            json!({"command":"job.create","project":project,"title":"Manual acceptance"}),
            WriteOptions {
                session_ref: Some(ORIGINAL_SESSION.into()),
                ..WriteOptions::default()
            },
        )
        .await
        .unwrap()
        .result;
    let state = SqliteState::in_memory().await.unwrap();
    let topic = map_topic(&state, &feishu("oc_group"), ORIGINAL_SESSION, "om_original").await;
    let channel = feishu_channel();
    let engine = task_engine(&state, &channel, &service);
    observe_chat(&engine, &feishu("oc_direct"), "owner", true).await;

    let before = ignore_previous_task_events(&state, &service).await;
    service
        .execute(
            json!({"command":"job.approve","job":job["id"]}),
            WriteOptions {
                actor_ref: "user:obsidian".into(),
                ..WriteOptions::default()
            },
        )
        .await
        .unwrap();
    let events = service
        .store()
        .events(job["id"].as_str(), before, 10)
        .await
        .unwrap();
    let completed = events
        .iter()
        .find(|event| event.event_type == "job.completed")
        .unwrap();
    assert_eq!(completed.session_ref, None);
    refresh_and_deliver_tasks(&engine).await.unwrap();

    assert_task_update(&channel, &[topic], "Manual acceptance", "Original");
}

#[tokio::test]
async fn task_update_without_a_session_route_uses_only_authorized_dms_once_each() {
    let (_directory, service, task) = task_fixture_in_session(Some(ORIGINAL_SESSION)).await;
    let job = prepare_followup(&service, &task).await;
    let state = SqliteState::in_memory().await.unwrap();
    let direct = feishu("oc_direct");
    let legacy_direct = feishu("oc_legacy_direct");
    let revoked = feishu("oc_revoked");
    let group = feishu("oc_group");
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Feishu),
        legacy_direct_chats: HashSet::from([legacy_direct.clone()]),
        removed_lifecycle_owners: HashSet::from(["removed-owner".into()]),
        ..Default::default()
    });
    for (parent, session, root) in [
        (&direct, "thr_a", "om_distinct_a"),
        (&direct, "thr_b", "om_distinct_b"),
        (&group, "thr_group", "om_distinct_group"),
    ] {
        let topic = map_topic(&state, parent, session, root).await;
        state
            .attach(&topic, &SessionId::new(session))
            .await
            .unwrap();
    }
    let engine = task_engine(&state, &channel, &service);
    engine.restore_bindings().await.unwrap();
    for (chat, owner, verified) in [
        (&direct, "owner", true),
        (&legacy_direct, "owner", false),
        (&revoked, "removed-owner", true),
        (&group, "owner", false),
    ] {
        observe_chat(&engine, chat, owner, verified).await;
    }

    ignore_previous_task_events(&state, &service).await;
    reject_job(
        &service,
        &job,
        EVENT_SESSION,
        "Review without a session route",
    )
    .await;
    refresh_and_deliver_tasks(&engine).await.unwrap();
    refresh_and_deliver_tasks(&engine).await.unwrap();

    assert_task_update(
        &channel,
        &[direct, legacy_direct],
        "Review without a session route",
        "Event session",
    );
    assert_eq!(
        state
            .topics_for_channel(ChannelKind::Feishu)
            .await
            .unwrap()
            .len(),
        3
    );
}

async fn prepare_followup(service: &Service, task: &str) -> String {
    let job = service.store().snapshot().await.unwrap().jobs[0].id.clone();
    service
        .execute(
            json!({"command":"task.done","task":task}),
            task_write_options(service, task).await,
        )
        .await
        .unwrap();
    service
        .execute(
            json!({"command":"job.followup","job":job,"prompt":"Continue review"}),
            WriteOptions {
                session_ref: Some(FOLLOWUP_SESSION.into()),
                ..WriteOptions::default()
            },
        )
        .await
        .unwrap();
    service
        .execute(
            json!({"command":"job.submit","job":job}),
            WriteOptions::default(),
        )
        .await
        .unwrap();
    job
}

async fn reject_job(service: &Service, job: &str, session: &str, reason: &str) {
    service
        .execute(
            json!({"command":"job.reject","job":job,"reason":reason}),
            WriteOptions {
                session_ref: Some(session.into()),
                ..WriteOptions::default()
            },
        )
        .await
        .unwrap();
}

async fn ignore_previous_task_events(state: &SqliteState, service: &Service) -> i64 {
    let before = service.store().latest_sequence().await.unwrap();
    assert_eq!(
        state.notification_cursor("default", before).await.unwrap(),
        before
    );
    before
}

fn feishu(chat: &str) -> ConversationRef {
    ConversationRef::new(ChannelKind::Feishu, chat)
}

fn feishu_channel() -> Arc<FakeChannel> {
    Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Feishu),
        ..Default::default()
    })
}

fn task_engine(state: &SqliteState, channel: &Arc<FakeChannel>, service: &Arc<Service>) -> Engine {
    let agent = FakeAgent::new();
    for (id, title) in [
        (ORIGINAL_SESSION, "Original"),
        (FOLLOWUP_SESSION, "Followup"),
        (EVENT_SESSION, "Event session"),
    ] {
        let mut sessions = agent.sessions.lock().unwrap();
        let mut summary = sessions[0].clone();
        summary.id = SessionId::new(id);
        summary.name = Some(title.into());
        sessions.push(summary);
    }
    Engine::new(Arc::new(agent), state.clone(), vec![channel.clone()])
        .with_task_board(service.clone())
}

async fn map_topic(
    state: &SqliteState,
    parent: &ConversationRef,
    session: &str,
    root: &str,
) -> ConversationRef {
    state
        .save_session_topic(parent, &SessionId::new(session), root)
        .await
        .unwrap();
    let topic = parent.with_topic_root(root);
    state
        .save_conversation_owner(&topic, "owner")
        .await
        .unwrap();
    topic
}

async fn observe_chat(engine: &Engine, chat: &ConversationRef, owner: &str, direct: bool) {
    engine
        .handle_inbound(
            InboundEnvelope::text(&chat.conversation_id, chat.clone(), owner, "/help")
                .with_direct_chat(direct),
        )
        .await
        .unwrap();
}

fn assert_task_update(
    channel: &FakeChannel,
    expected: &[ConversationRef],
    text: &str,
    title: &str,
) {
    let messages: Vec<_> = channel
        .sent()
        .into_iter()
        .filter(|(_, view)| view.title == "Task update")
        .collect();
    assert_eq!(messages.len(), expected.len(), "{text}: {messages:?}");
    for (_, view) in &messages {
        assert!(
            view.body.starts_with(&format!("**Session:** {title}\n")),
            "{}",
            view.body
        );
    }
    for conversation in expected {
        assert!(
            messages
                .iter()
                .any(|(destination, view)| destination == conversation && view.body.contains(text)),
            "{text} at {conversation:?}: {messages:?}"
        );
    }
}
