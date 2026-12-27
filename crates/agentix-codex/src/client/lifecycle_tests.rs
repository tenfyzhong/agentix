use super::*;

use super::test_support as support;
use support::{MockCodexAppServer, MockThread, MockTurn};

#[tokio::test]
async fn watching_unbound_topic_tracks_native_exit_and_resume_without_attaching() {
    let (server, client, registry, session) = topic_lifecycle_fixture("unbound-topic").await;
    let mut events = client.subscribe();

    let connection = register_lifecycle_session(&registry, &session);
    client.watch_session_lifecycle(&session, false).await;
    registry.disconnect(connection);
    assert_eq!(
        next_session_lifecycle(&mut events).await,
        AgentEvent::SessionExited {
            session_id: session.to_string(),
        }
    );

    register_lifecycle_session(&registry, &session);
    assert_eq!(
        next_session_lifecycle(&mut events).await,
        AgentEvent::SessionResumed {
            session_id: session.to_string(),
        }
    );
    assert!(
        !server
            .request_methods()
            .await
            .iter()
            .any(|method| method == "thread/resume" || method == "thread/unsubscribe")
    );
}

#[tokio::test]
async fn initial_proxy_registration_recovers_an_attachment_without_a_resume_notice() {
    let (_server, client, registry, session) = topic_lifecycle_fixture("saved-topic").await;
    let mut events = client.subscribe();

    client.watch_session_lifecycle(&session, false).await;
    assert!(matches!(
        client.attach(&session).await,
        Err(AgentError::Unavailable(_))
    ));
    register_lifecycle_session(&registry, &session);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .expect("attachment recovery should be published")
            .unwrap(),
        AgentEvent::SessionAvailable {
            session_id: session.to_string(),
        }
    );
    assert!(client.subscriptions.lock().await.contains(&session));
}

#[tokio::test]
async fn attached_topic_watch_publishes_each_lifecycle_transition_once() {
    let (_server, client, registry, session) = topic_lifecycle_fixture("attached-topic").await;
    let mut events = client.subscribe();

    let connection = register_lifecycle_session(&registry, &session);
    client.attach(&session).await.unwrap();
    client.watch_session_lifecycle(&session, false).await;
    registry.disconnect(connection);
    assert_eq!(
        next_session_lifecycle(&mut events).await,
        AgentEvent::SessionExited {
            session_id: session.to_string(),
        }
    );
    let connection = register_lifecycle_session(&registry, &session);
    assert_eq!(
        next_session_lifecycle(&mut events).await,
        AgentEvent::SessionResumed {
            session_id: session.to_string(),
        }
    );
    let barrier = SessionId::new("other-topic");
    let other_connection = register_lifecycle_session(&registry, &barrier);
    client.watch_session_lifecycle(&barrier, false).await;
    registry.disconnect(other_connection);
    assert_eq!(
        next_session_lifecycle(&mut events).await,
        AgentEvent::SessionExited {
            session_id: barrier.to_string(),
        }
    );
    registry.disconnect(connection);
}

#[tokio::test]
async fn topic_resume_still_arrives_when_attachment_recovery_fails() {
    let (server, client, registry, session) = topic_lifecycle_fixture("returning-topic").await;
    let mut events = client.subscribe();
    let connection = register_lifecycle_session(&registry, &session);
    client.attach(&session).await.unwrap();
    client.watch_session_lifecycle(&session, false).await;
    registry.disconnect(connection);
    assert_eq!(
        next_session_lifecycle(&mut events).await,
        AgentEvent::SessionExited {
            session_id: session.to_string(),
        }
    );
    // Proxy registration returns before the app-server can read the thread.
    server.remove_thread(session.as_str()).await;
    register_lifecycle_session(&registry, &session);
    assert_eq!(
        next_session_lifecycle(&mut events).await,
        AgentEvent::SessionResumed {
            session_id: session.to_string(),
        }
    );
    assert!(!client.subscriptions.lock().await.contains(&session));
}

#[tokio::test]
async fn first_codex_subscriber_replays_startup_switch_and_pending_question() {
    let (_server, client, registry, session) = topic_lifecycle_fixture("before").await;
    let owner = record_startup_events(&registry, &session);
    let mut cursor = 0;
    forward_registry_events(&client, &registry, &mut cursor);
    assert_eq!(cursor, 0, "the journal was consumed without a subscriber");

    assert_startup_events(&mut client.subscribe(), "", &owner).await;
}

#[tokio::test]
async fn namespaced_codex_replays_startup_events_after_the_engine_subscribes() {
    let (_server, client, registry, session) = topic_lifecycle_fixture("before").await;
    let owner = record_startup_events(&registry, &session);
    let backends = agentix_core::AgentRegistry::new(vec![(
        agentix_domain::AgentKind::Codex,
        Arc::new(client.clone()),
    )])
    .unwrap();
    assert_eq!(
        client.events.receiver_count(),
        0,
        "the backend consumed startup events before the engine subscription"
    );

    assert_namespaced_startup_events(&client, &backends, &owner).await;
}

#[tokio::test]
async fn deferred_codex_can_restore_before_replaying_startup_events() {
    let (server, client, registry, session) = topic_lifecycle_fixture("before").await;
    server
        .add_thread(MockThread::new("after", "New topic", "/work"))
        .await;
    let owner = record_startup_events(&registry, &session);
    let kind = agentix_domain::AgentKind::Codex;
    let deferred = agentix_core::DeferredAgent::new_for_kind(kind, "/work".into(), {
        let client: Arc<dyn AgentAdapter> = Arc::new(client.clone());
        move || std::future::ready(Ok(client.clone()))
    });
    let backends = agentix_core::AgentRegistry::new(vec![(kind, Arc::new(deferred))]).unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Ok(page) = backends.list_sessions(None, 25).await
                && page
                    .sessions
                    .iter()
                    .any(|summary| summary.id.as_str() == "codex:after")
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the deferred backend must be available before the engine subscribes");
    assert_eq!(client.events.receiver_count(), 0);
    assert_namespaced_startup_events(&client, &backends, &owner).await;
}

async fn assert_namespaced_startup_events(
    client: &CodexClient,
    backends: &agentix_core::AgentRegistry,
    owner: &str,
) {
    let mut events = backends.subscribe();
    client
        .events
        .send(AgentEvent::SessionTitleChanged {
            session_id: "after".into(),
            title: "Immediate notification".into(),
        })
        .expect("the inner stream must be subscribed before the registry subscribe returns");
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let event = events.recv().await.unwrap();
                if matches!(&event, AgentEvent::SessionTitleChanged { title, .. } if title == "Immediate notification") {
                    return event;
                }
            }
        })
        .await
        .unwrap(),
        AgentEvent::SessionTitleChanged {
            session_id: "codex:after".into(),
            title: "Immediate notification".into(),
        },
    );
    assert_startup_events(&mut events, "codex:", owner).await;
}

fn record_startup_events(registry: &crate::ClientRegistry, old: &SessionId) -> String {
    let connection = register_lifecycle_session(registry, old);
    let owner = registry.snapshot()[0].client_id.clone();
    assert!(registry.set_requested_switch(old.as_str(), &owner, true));
    registry.client_message(connection, &json!({"id": 2, "method": "thread/start"}));
    registry.server_message(
        connection,
        &json!({"id": 2, "result": {"thread": {"id": "after"}}}),
    );
    for id in [90, 91] {
        registry.server_frame(
            connection,
            &json!({"id": id, "method": "item/tool/requestUserInput", "params": {
                "threadId": "after", "turnId": "turn", "itemId": format!("question-{id}"), "questions": []
            }})
            .to_string(),
        );
    }
    registry.complete_question(&json!(90));
    owner
}

async fn assert_startup_events(
    events: &mut broadcast::Receiver<AgentEvent>,
    prefix: &str,
    owner: &str,
) {
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut started = false;
        let mut replaced = false;
        loop {
            match events.recv().await.unwrap() {
                AgentEvent::SessionSwitchStarted {
                    session_id,
                    client_id,
                } => {
                    assert!(!started);
                    assert_eq!(session_id, format!("{prefix}before"));
                    assert_eq!(client_id, owner);
                    started = true;
                }
                AgentEvent::SessionReplaced {
                    session_id,
                    replacement_session_id,
                    client_id,
                } => {
                    assert!(started);
                    assert!(!replaced);
                    assert_eq!(session_id, format!("{prefix}before"));
                    assert_eq!(replacement_session_id, format!("{prefix}after"));
                    assert_eq!(client_id, owner);
                    replaced = true;
                }
                AgentEvent::InteractionRequested(request) => {
                    assert!(replaced);
                    assert_eq!(request.session_id, format!("{prefix}after"));
                    assert_eq!(request.item_id.as_deref(), Some("question-91"));
                    assert_eq!(request.rpc_id.is_string(), !prefix.is_empty());
                    if prefix.is_empty() {
                        assert_eq!(request.rpc_id, json!(91));
                    }
                    return;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("startup switch and pending question must reach the subscriber");
}

async fn topic_lifecycle_fixture(
    id: &str,
) -> (
    MockCodexAppServer,
    CodexClient,
    crate::ClientRegistry,
    SessionId,
) {
    let server = MockCodexAppServer::start();
    let session = SessionId::new(id);
    server
        .add_thread(MockThread::new(id, "Session topic", "/work"))
        .await;
    let registry = crate::ClientRegistry::default();
    let client = CodexClient::connect_with_registry(
        server.endpoint(),
        Path::new("must-not-launch"),
        Path::new("/tmp"),
        false,
        registry.clone(),
    )
    .await
    .unwrap();
    (server, client, registry, session)
}

fn register_lifecycle_session(registry: &crate::ClientRegistry, session: &SessionId) -> u64 {
    let connection = registry.connect(None);
    registry.client_message(connection, &json!({"id": 1, "method": "thread/resume"}));
    registry.server_message(
        connection,
        &json!({"id": 1, "result": {"thread": {"id": session.as_str()}}}),
    );
    connection
}

async fn next_session_lifecycle(events: &mut broadcast::Receiver<AgentEvent>) -> AgentEvent {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let event = events.recv().await.unwrap();
            if matches!(
                event,
                AgentEvent::SessionExited { .. } | AgentEvent::SessionResumed { .. }
            ) {
                return event;
            }
        }
    })
    .await
    .expect("the session lifecycle transition should be published")
}

#[tokio::test]
async fn offline_proxy_attachment_waits_for_registration_and_recovers() {
    for read_only in [false, true] {
        let server = MockCodexAppServer::start();
        server
            .add_thread(MockThread::new("saved", "Saved", "/work"))
            .await;
        if read_only {
            server.set_active_writer("saved").await;
        }
        let registry = crate::ClientRegistry::default();
        let client = CodexClient::connect_with_registry(
            server.endpoint(),
            Path::new("must-not-launch"),
            Path::new("/tmp"),
            false,
            registry.clone(),
        )
        .await
        .unwrap();
        let session = SessionId::new("saved");
        let mut events = client.subscribe();
        let error = client.attach(&session).await.unwrap_err();
        assert!(matches!(error, AgentError::Unavailable(_)), "{error}");
        assert!(client.process_sessions.lock().await.contains(&session));
        assert!(
            client
                .exited_process_sessions
                .lock()
                .await
                .contains(&session)
        );
        assert!(
            !server
                .request_methods()
                .await
                .iter()
                .any(|m| m == "thread/resume")
        );

        let connection = registry.connect(None);
        registry.client_message(connection, &json!({"id": 1, "method": "thread/resume"}));
        registry.server_message(
            connection,
            &json!({"id": 1, "result": {"thread": {"id": "saved"}}}),
        );
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                if let AgentEvent::SessionResumed { session_id } = events.recv().await.unwrap() {
                    assert_eq!(session_id, "saved");
                    break;
                }
            }
        })
        .await
        .expect("saved attachment must recover after client registration");
        assert_eq!(client.is_read_only(&session).await, read_only);
        assert_eq!(
            client.subscriptions.lock().await.contains(&session),
            !read_only
        );
        assert!(
            !client
                .exited_process_sessions
                .lock()
                .await
                .contains(&session)
        );
        assert!(!client.resume_exited_session(&session).await.unwrap());
    }
}

#[tokio::test]
async fn managed_session_matching_excludes_subagents_before_assigning_terminal_slots() {
    use crate::process::{DaemonClient, RunningProcessSnapshot, resolve_running_sessions};

    for source in [
        json!({"subAgent": {"thread_spawn": {"parent_thread_id": "parent", "depth": 1}}}),
        json!({"subAgent": "review"}),
        json!({"subAgent": "compact"}),
        json!({"subAgent": "memory_consolidation"}),
        json!({"subAgent": {"other": "helper"}}),
    ] {
        let server = MockCodexAppServer::start();
        server
            .add_thread(MockThread::new("parent", "Parent", "/work"))
            .await;
        let mut child = MockThread::new("child", "Child", "/work").with_turn(
            MockTurn::in_progress_with_output("child_turn", "Delegated work", ""),
        );
        child.source = source.clone();
        server.add_thread(child).await;
        let mut client = CodexClient::connect(server.endpoint()).await.unwrap();

        // A custom socket retains the app-server's loaded-thread view.
        assert_eq!(
            client.list_sessions(None, 25).await.unwrap().sessions.len(),
            2
        );
        let endpoint = CodexEndpoint::parse_with_codex_home(
            "unix://",
            Some(server.endpoint().socket_path().parent().unwrap()),
        )
        .unwrap();
        client.process_discovery = CodexProcessDiscovery::for_endpoint(&endpoint);
        let (ids, _) = client.loaded_session_ids(None, None).await.unwrap();
        let loaded = client.read_sessions(&ids).await.unwrap();
        let selected = resolve_running_sessions(
            &loaded,
            &RunningProcessSnapshot {
                daemon_clients: vec![DaemonClient {
                    pid: 1,
                    cwd: "/work".into(),
                    terminal: None,
                }],
                ..RunningProcessSnapshot::default()
            },
        );
        assert_eq!(
            selected.ids,
            HashSet::from([SessionId::new("parent")]),
            "a higher-priority subagent must not displace its parent: {source}"
        );
        assert_eq!(loaded.len(), 1, "subagents must be removed before matching");
    }
}

async fn fixture() -> (MockCodexAppServer, CodexClient, SessionId) {
    let server = MockCodexAppServer::start();
    server
        .add_thread(MockThread::new("thr_observed", "Observed", "/work"))
        .await;
    server.set_active_writer("thr_observed").await;
    // The monitor uses the local service's running-thread list; attach sees the
    // discovery-enabled configuration without inspecting the test machine.
    let mut client = CodexClient::connect(server.endpoint()).await.unwrap();
    let endpoint = CodexEndpoint::parse_with_codex_home(
        "unix://",
        Some(server.endpoint().socket_path().parent().unwrap()),
    )
    .unwrap();
    client.process_discovery = CodexProcessDiscovery::for_endpoint(&endpoint);
    (server, client, SessionId::new("thr_observed"))
}

#[tokio::test]
async fn observed_attachment_tracks_exit_and_reappearance_without_acquiring_writer() {
    let (server, client, session) = fixture().await;
    client.attach(&session).await.unwrap();
    assert!(
        client.process_sessions.lock().await.contains(&session),
        "observed sessions must be watched"
    );
    assert!(!client.subscriptions.lock().await.contains(&session));
    let mut events = client.subscribe();
    server.remove_thread(session.as_str()).await;
    let exited = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            if let event @ AgentEvent::SessionExited { .. } = events.recv().await.unwrap() {
                break event;
            }
        }
    })
    .await
    .expect("external writer exit must be reported");
    assert_eq!(
        exited,
        AgentEvent::SessionExited {
            session_id: session.to_string()
        }
    );
    assert!(client.is_read_only(&session).await);
    server
        .add_thread(MockThread::new(session.as_str(), "Returned", "/work"))
        .await;
    let resumed = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let event @ AgentEvent::SessionResumed { .. } = events.recv().await.unwrap() {
                break event;
            }
        }
    })
    .await
    .expect("observed session reappearance must be reported");
    assert_eq!(
        resumed,
        AgentEvent::SessionResumed {
            session_id: session.to_string()
        }
    );
    assert!(client.is_read_only(&session).await);
    assert!(!client.subscriptions.lock().await.contains(&session));
    assert!(
        !client
            .exited_process_sessions
            .lock()
            .await
            .contains(&session)
    );
    let methods = server.request_methods().await;
    assert_eq!(methods.iter().filter(|m| *m == "thread/resume").count(), 1);
    assert!(!methods.iter().any(|m| m == "thread/unsubscribe"));
    client.unsubscribe(&session).await.unwrap();
}

#[tokio::test]
async fn observed_reappearance_does_not_attempt_a_resume_rpc() {
    let (server, client, session) = fixture().await;
    client.attach(&session).await.unwrap();
    client
        .exited_process_sessions
        .lock()
        .await
        .insert(session.clone());
    let mut events = client.subscribe();
    assert!(client.resume_exited_session(&session).await.unwrap());
    assert!(matches!(
        events.recv().await.unwrap(),
        AgentEvent::SessionResumed { .. }
    ));
    assert!(
        !client.resume_exited_session(&session).await.unwrap(),
        "no duplicate lifecycle event"
    );
    assert!(client.is_read_only(&session).await);
    assert!(!client.subscriptions.lock().await.contains(&session));
    assert_eq!(
        server
            .request_methods()
            .await
            .iter()
            .filter(|m| *m == "thread/resume")
            .count(),
        1
    );
}

#[tokio::test]
async fn detaching_an_observed_session_clears_all_lifecycle_tracking() {
    let (server, client, session) = fixture().await;
    client.attach(&session).await.unwrap();
    client.process_sessions.lock().await.insert(session.clone());
    client
        .exited_process_sessions
        .lock()
        .await
        .insert(session.clone());
    client.unsubscribe(&session).await.unwrap();
    assert!(!client.process_sessions.lock().await.contains(&session));
    assert!(
        !client
            .exited_process_sessions
            .lock()
            .await
            .contains(&session)
    );
    assert!(!client.is_read_only(&session).await);
    assert!(
        !server
            .request_methods()
            .await
            .iter()
            .any(|m| m == "thread/unsubscribe")
    );
}

#[tokio::test]
async fn final_client_drop_releases_background_tasks_and_upstream_state() {
    for proxied in [false, true] {
        let server = MockCodexAppServer::start();
        let directory = tempfile::tempdir().unwrap();
        let client = if proxied {
            CodexClient::connect_with_proxy(
                &format!("unix://{}", directory.path().join("proxy.sock").display()),
                server.endpoint(),
                Path::new("must-not-launch"),
                directory.path(),
                false,
            )
            .await
            .unwrap()
        } else {
            CodexClient::connect(server.endpoint()).await.unwrap()
        };
        let writer = Arc::downgrade(&client.writer);
        let pending = Arc::downgrade(&client.pending);
        let clone = client.clone();
        drop(client);
        clone
            .request("thread/loaded/list", json!({}))
            .await
            .unwrap();
        assert!(writer.upgrade().is_some());
        drop(clone);
        tokio::time::timeout(Duration::from_secs(2), async {
            while writer.upgrade().is_some() || pending.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("background reader/monitor retained the dropped client's upstream state");
        if proxied {
            assert!(!directory.path().join("proxy.sock").exists());
        }
    }
}

#[tokio::test]
async fn managed_proxy_tracks_same_directory_clients_and_releases_its_runtime() {
    for listen_ws in [false, true] {
        let server = MockCodexAppServer::start();
        for id in ["a", "b"] {
            server.add_thread(MockThread::new(id, id, "/same")).await;
        }
        let directory = tempfile::tempdir().unwrap();
        let listen = if listen_ws {
            "ws://127.0.0.1:0".to_owned()
        } else {
            format!("unix://{}", directory.path().join("proxy.sock").display())
        };
        let client = CodexClient::connect_with_proxy(
            &listen,
            server.endpoint(),
            Path::new("must-not-launch"),
            directory.path(),
            false,
        )
        .await
        .unwrap();
        let endpoint = client.runtime.as_ref().unwrap().proxy.endpoint().to_owned();
        let registry = client.registry.as_ref().unwrap().clone();
        assert!(
            client
                .list_sessions(None, 25)
                .await
                .unwrap()
                .sessions
                .is_empty()
        );
        let mut clients = Vec::new();
        for id in ["a", "b"] {
            let mut socket = crate::proxy::open_socket(&endpoint).await.unwrap();
            socket
                .send(Message::text(
                    json!({
                        "id": 1, "method": "thread/resume", "params": {"threadId": id, "excludeTurns": true}
                    })
                    .to_string(),
                ))
                .await
                .unwrap();
            loop {
                let message = socket.next().await.unwrap().unwrap();
                let value: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
                if value["id"] == 1 {
                    assert_eq!(value["result"]["thread"]["id"], id, "{value}");
                    break;
                }
            }
            clients.push(socket);
        }
        assert_eq!(
            client.list_sessions(None, 25).await.unwrap().sessions.len(),
            2
        );
        drop(clients.pop());
        tokio::time::timeout(Duration::from_secs(2), async {
            while registry.snapshot().len() != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let page = client.list_sessions(None, 25).await.unwrap();
        assert_eq!(page.sessions.len(), 1);
        assert_eq!(page.sessions[0].id.as_str(), "a");
        let loaded = client
            .request("thread/loaded/list", json!({}))
            .await
            .unwrap();
        assert!(loaded["data"].as_array().unwrap().contains(&json!("b")));
        assert!(
            AgentAdapter::attach(&client, &SessionId::new("b"))
                .await
                .is_err()
        );
        drop(client);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !registry.snapshot().is_empty() {
                tokio::task::yield_now().await;
            }
            let remaining = clients[0].next().await;
            assert!(remaining.is_none() || remaining.unwrap().is_err());
            if !listen_ws {
                while directory.path().join("proxy.sock").exists() {
                    tokio::task::yield_now().await;
                }
            }
        })
        .await
        .unwrap();
        let direct = CodexClient::connect(server.endpoint()).await.unwrap();
        direct
            .request("thread/loaded/list", json!({}))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn proxy_workspace_start_requires_the_requested_pane_even_for_one_same_directory_session() {
    let server = MockCodexAppServer::start();
    server
        .add_thread(MockThread::new("other", "Other pane", "/same"))
        .await;
    let mut client = CodexClient::connect(server.endpoint()).await.unwrap();
    let registry = crate::ClientRegistry::default();
    let owner = registry.connect(None);
    registry.client_message(owner, &json!({"id":1,"method":"thread/start"}));
    registry.server_message(owner, &json!({"id":1,"result":{"thread":{"id":"other"}}}));
    client.registry = Some(registry);

    for multiplexer in [
        agentix_domain::MultiplexerKind::Rex,
        agentix_domain::MultiplexerKind::Rmux,
        agentix_domain::MultiplexerKind::Tmux,
    ] {
        let location = TerminalLocation {
            multiplexer,
            session: "work".into(),
            window_index: "1".into(),
            window_name: "codex".into(),
            pane_index: "0".into(),
            pane_id: "%1".into(),
        };
        let result = client
            .wait_for_workspace_session(&location, &HashSet::new(), Path::new("/same"))
            .await;
        assert!(
            matches!(result, Err(AgentError::Rejected(error)) if error.contains("multiplexer is not configured"))
        );
    }
}

fn snapshot_with_items(count: usize) -> agentix_domain::TurnSummary {
    agentix_domain::TurnSummary {
        id: "turn".into(),
        status: agentix_domain::TurnStatus::InProgress,
        user_text: Some("prompt".into()),
        agent_text: None,
        tools: vec![],
        items: (0..count)
            .map(|index| agentix_domain::ItemSummary {
                id: format!("item-{index:06}"),
                kind: "commandExecution".into(),
                text: Some("x".repeat(128)),
                status: Some("completed".into()),
            })
            .collect(),
    }
}

#[tokio::test]
async fn observed_snapshot_diff_preserves_full_equality_and_new_item_order() {
    let server = MockCodexAppServer::start();
    let client = CodexClient::connect(server.endpoint()).await.unwrap();
    let mut events = client.subscribe();
    for count in [8, 128] {
        let mut old = snapshot_with_items(count);
        old.items[0].text = None;
        old.items[1].status = None;
        let mut duplicate = old.items[3].clone();
        duplicate.text = Some("same ID with another old value".into());
        old.items.push(duplicate.clone());
        let mut changed_kind = old.items[2].clone();
        changed_kind.kind = "reasoning".into();
        let mut changed_text = old.items[0].clone();
        changed_text.text = Some(String::new());
        let mut changed_status = old.items[1].clone();
        changed_status.status = Some(String::new());
        let mut added = duplicate.clone();
        added.text = Some("new value".into());
        let expected = vec![
            changed_kind,
            changed_text,
            changed_status,
            added.clone(),
            added,
        ];
        let mut next = old.clone();
        next.items = vec![duplicate, old.items[3].clone()];
        next.items.extend(expected.clone());
        let mut user_item = old.items[4].clone();
        user_item.kind = "userMessage".into();
        next.items.push(user_item);
        client
            .publish_turn_snapshot(&SessionId::new("s"), Some(&old), &next)
            .await;
        let mut actual = vec![];
        while let Ok(event) = events.try_recv() {
            let AgentEvent::ItemCompleted { item, .. } = event else {
                panic!("unexpected snapshot event: {event:?}");
            };
            actual.push(item);
        }
        assert_eq!(actual, expected);
    }
}

#[tokio::test]
#[ignore = "manual snapshot diff scaling benchmark"]
async fn observed_snapshot_diff_scales_with_item_count() {
    let server = MockCodexAppServer::start();
    let client = CodexClient::connect(server.endpoint()).await.unwrap();
    let session = SessionId::new("s");
    let mut medians = vec![];
    for count in [128, 4096] {
        let old = snapshot_with_items(count);
        let mut next = old.clone();
        next.items.last_mut().unwrap().text = Some("changed output".into());
        let mut samples = vec![];
        for _ in 0..3 {
            let started = std::time::Instant::now();
            for _ in 0..10 {
                client
                    .publish_turn_snapshot(
                        &session,
                        Some(std::hint::black_box(&old)),
                        std::hint::black_box(&next),
                    )
                    .await;
            }
            samples.push(started.elapsed());
        }
        samples.sort_unstable();
        eprintln!(
            "PERF snapshot_diff items={count} median_us={} samples={samples:?}",
            samples[1].as_micros() / 10
        );
        medians.push(samples[1]);
    }
    assert!(
        medians[1] < medians[0] * 96,
        "32x more items must not produce quadratic diff growth: {medians:?}"
    );
}

#[tokio::test]
async fn exit_requires_an_original_cli_instead_of_reporting_detachment() {
    let server = MockCodexAppServer::start();
    server
        .add_thread(MockThread::new("exit_thread", "Exit", "/work"))
        .await;
    let client = CodexClient::connect(server.endpoint()).await.unwrap();
    let result = client
        .run_session_command(&SessionId::new("exit_thread"), SessionCommand::Exit)
        .await;
    assert!(matches!(result, Err(AgentError::Rejected(_))), "{result:?}");
    assert!(
        !server
            .request_methods()
            .await
            .iter()
            .any(|method| method == "thread/unsubscribe")
    );
}
