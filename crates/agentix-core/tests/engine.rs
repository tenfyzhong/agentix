use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use agentix_core::{
    ActionStyle, AgentAdapter, AgentError, AgentEvent, ChannelAdapter, ChannelError, ChannelKind,
    CommandMenu, ConversationRef, Engine, EngineError, HistoryPage, InboundEnvelope,
    InteractionDecision, InteractionKind, InteractionRequest, ItemSummary, MessageRef,
    MultiplexerMutation, MultiplexerMutationResult, MultiplexerPane, MultiplexerSession,
    MultiplexerSnapshot, MultiplexerWindow, OutboundView, QueuedPrompt, QueuedPromptPort,
    SessionCommand, SessionCommandChoice, SessionCommandResult, SessionControlPort, SessionId,
    SessionPage, SessionStatus, SessionSummary, SqliteState, TerminalLocation, ToolSummary,
    TurnStatus, TurnSummary, WorkspaceRuntimePort,
};
use async_trait::async_trait;
use tempfile::tempdir;
use tokio::sync::broadcast;

#[tokio::test]
async fn antigravity_new_waits_for_first_input_before_starting_handoff() {
    use agentix_core::{AgentKind, AgentRegistry};
    let agent = Arc::new(FakeAgent::new());
    let registry = AgentRegistry::new(vec![(AgentKind::Antigravity, agent.clone())]).unwrap();
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(
        Arc::new(registry),
        state.clone(),
        vec![Arc::new(FakeChannel::default())],
    );
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach antigravity:thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/new"))
        .await
        .unwrap();
    assert!(
        state.session_switch(&chat).await.unwrap().is_none(),
        "agy allocates its new identity only after input; do not queue that input awaiting an identity"
    );
    engine
        .handle_inbound(inbound("chat-a", "first new input"))
        .await
        .unwrap();
    assert!(
        agent
            .calls()
            .contains(&"start:thr_a:first new input".to_owned())
    );
    engine
        .handle_agent_event(AgentEvent::SessionSwitchStarted {
            session_id: "antigravity:thr_a".into(),
            client_id: "host".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionReplaced {
            session_id: "antigravity:thr_a".into(),
            replacement_session_id: "antigravity:thr_b".into(),
            client_id: "host".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        state.current_session(&chat).await.unwrap(),
        Some(SessionId::new("antigravity:thr_b"))
    );
}

#[tokio::test]
async fn antigravity_first_input_handoff_preserves_pending_card() {
    use agentix_core::{AgentKind, AgentRegistry, EngineWork};
    for deliver_card_first in [false, true] {
        let gate = Arc::new(tokio::sync::Notify::new());
        let mut adapter = FakeAgent::new();
        adapter.start_gate = Some(gate.clone());
        let history_turns = adapter.history_turns.clone();
        let registry = AgentRegistry::new(vec![(
            AgentKind::Antigravity,
            Arc::new(adapter) as Arc<dyn AgentAdapter>,
        )])
        .unwrap();
        let channel = Arc::new(FakeChannel::default());
        let engine = Engine::new(
            Arc::new(registry),
            SqliteState::in_memory().await.unwrap(),
            vec![channel.clone()],
        );
        engine
            .handle_inbound(inbound("chat-a", "/attach antigravity:thr_a"))
            .await
            .unwrap();
        let release = tokio_util::sync::CancellationToken::new();
        *channel.next_send_gate.lock().unwrap() =
            Some((tokio_util::sync::CancellationToken::new(), release.clone()));
        engine
            .execute_work(EngineWork::Inbound(inbound("chat-a", "handoff prompt")))
            .await
            .unwrap();
        if deliver_card_first {
            release.cancel();
            apply_next_pending_input(&engine).await;
        }
        *history_turns.lock().unwrap() = vec![TurnSummary {
            id: "turn_new".into(),
            status: TurnStatus::InProgress,
            user_text: Some("handoff prompt".into()),
            agent_text: None,
            tools: Vec::new(),
            items: Vec::new(),
        }];
        for event in [
            AgentEvent::SessionSwitchStarted {
                session_id: "antigravity:thr_a".into(),
                client_id: "host".into(),
            },
            AgentEvent::SessionReplaced {
                session_id: "antigravity:thr_a".into(),
                replacement_session_id: "antigravity:thr_b".into(),
                client_id: "host".into(),
            },
            AgentEvent::SessionResumed {
                session_id: "antigravity:thr_b".into(),
            },
            AgentEvent::TurnStarted {
                session_id: "antigravity:thr_b".into(),
                turn_id: "turn_new".into(),
            },
        ] {
            engine.handle_agent_event(event).await.unwrap();
        }
        if !deliver_card_first {
            release.cancel();
            apply_next_pending_input(&engine).await;
        }
        engine
            .handle_agent_event(AgentEvent::AgentMessageDelta {
                session_id: "antigravity:thr_b".into(),
                turn_id: "turn_new".into(),
                item_id: "answer".into(),
                delta: "handoff answer".into(),
            })
            .await
            .unwrap();
        engine
            .handle_agent_event(AgentEvent::TurnCompleted {
                session_id: "antigravity:thr_b".into(),
                turn_id: "turn_new".into(),
                status: TurnStatus::Completed,
                error: None,
            })
            .await
            .unwrap();
        gate.notify_one();
        apply_next_pending_input(&engine).await;
        let prompt_cards = channel
            .messages
            .lock()
            .unwrap()
            .values()
            .filter(|view| view.body.contains("handoff prompt"))
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            prompt_cards.len(),
            1,
            "first input must keep one card across native identity handoff"
        );
        assert!(prompt_cards[0].body.contains("handoff answer"));
        assert!(engine.working_turns().await.is_empty());
    }
}

#[tokio::test]
async fn native_terminal_interaction_can_be_cancelled_without_a_session_switch() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(InteractionRequest {
            rpc_id: serde_json::json!("terminal:fixture"),
            method: "agentix/terminal/interaction".into(),
            session_id: "thr_a".into(),
            turn_id: "terminal".into(),
            item_id: None,
            kind: InteractionKind::CommandApproval,
            title: "Future native picker".into(),
            detail: "Choose".into(),
            available_decisions: vec!["1. First".into(), "2. Second".into(), "cancel".into()],
            payload: serde_json::json!({"terminal":true,"cancelable":true,"sessionSwitch":false}),
            auto_resolution_ms: None,
        }))
        .await
        .unwrap();
    assert_eq!(channel.sent().last().unwrap().1.actions.len(), 3);
    assert!(agent.interaction_decisions().is_empty());
    engine
        .handle_inbound(inbound("chat-a", "/cancel"))
        .await
        .unwrap();
    let answers = agent.interaction_decisions();
    assert_eq!(answers.len(), 1);
    assert_eq!(
        answers[0].response,
        serde_json::json!({"decision":"cancel"})
    );
}

#[tokio::test]
async fn disconnect_invalidates_listed_idle_sessions_even_after_they_disappear() {
    use agentix_core::{AgentKind, AgentRegistry};
    let pi = Arc::new(FakeAgent::new());
    let registry = AgentRegistry::new(vec![(AgentKind::Pi, pi.clone())]).unwrap();
    registry.list_sessions(None, 10).await.unwrap();
    let mut events = registry.subscribe();
    pi.sessions.lock().unwrap().clear();
    pi.events
        .send(AgentEvent::Disconnected {
            generation: 1,
            reason: "disappeared".into(),
        })
        .unwrap();
    let event = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        event,
        AgentEvent::SessionStatusChanged {
            status: SessionStatus::Offline,
            ..
        }
    ));
}

#[tokio::test]
async fn unavailable_native_session_notice_names_the_original_host() {
    use agentix_core::{AgentKind, AgentRegistry};
    let mut pi = FakeAgent::new();
    pi.read_only = true;
    let registry = AgentRegistry::new(vec![(AgentKind::Pi, Arc::new(pi))]).unwrap();
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(registry),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach pi:thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "hello"))
        .await
        .unwrap();
    let body = channel.sent().last().unwrap().1.body.clone();
    assert!(body.contains("Pi"));
    assert!(!body.contains("Codex"));
}

#[tokio::test]
async fn backend_disconnect_expires_only_its_own_interaction_tokens() {
    for transport in [true, false] {
        use agentix_core::{AgentKind, AgentRegistry};
        let pi = Arc::new(FakeAgent::new());
        let omp = Arc::new(FakeAgent::new());
        let registry = AgentRegistry::new(vec![
            (AgentKind::Pi, pi.clone()),
            (AgentKind::Omp, omp.clone()),
        ])
        .unwrap();
        let mut events = registry.subscribe();
        for source in [&pi, &omp] {
            source
                .events
                .send(AgentEvent::InteractionRequested(user_input_request(
                    "same-rpc-id",
                    &serde_json::json!([]),
                )))
                .unwrap();
        }
        let mut tokens = HashMap::new();
        while tokens.len() < 2 {
            if let AgentEvent::InteractionRequested(request) =
                tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
                    .await
                    .unwrap()
                    .unwrap()
            {
                tokens.insert(request.session_id, request.rpc_id);
            }
        }
        assert_ne!(tokens["pi:thr_a"], tokens["omp:thr_a"]);
        let disconnect = if transport {
            AgentEvent::Disconnected {
                generation: 1,
                reason: "lost Pi".into(),
            }
        } else {
            AgentEvent::SessionStatusChanged {
                session_id: "thr_a".into(),
                status: SessionStatus::Offline,
            }
        };
        pi.events.send(disconnect).unwrap();
        loop {
            let event = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
                .await
                .unwrap()
                .unwrap();
            if matches!(
                event,
                AgentEvent::SessionStatusChanged {
                    status: SessionStatus::Offline,
                    ..
                }
            ) {
                break;
            }
        }
        assert!(
            registry
                .resolve_interaction(InteractionDecision {
                    rpc_id: tokens["pi:thr_a"].clone(),
                    response: serde_json::json!({})
                })
                .await
                .is_err()
        );
        registry
            .resolve_interaction(InteractionDecision {
                rpc_id: tokens["omp:thr_a"].clone(),
                response: serde_json::json!({}),
            })
            .await
            .unwrap();
        assert_eq!(
            omp.interaction_decisions.lock().unwrap()[0].rpc_id,
            serde_json::json!("same-rpc-id")
        );
        assert!(pi.interaction_decisions.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn session_picker_filters_by_backend() {
    use agentix_core::{AgentKind, AgentRegistry};
    let registry = AgentRegistry::new(vec![
        (AgentKind::Codex, Arc::new(FakeAgent::new())),
        (AgentKind::Pi, Arc::new(FakeAgent::new())),
    ])
    .unwrap();
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(registry),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/sessions pi"))
        .await
        .unwrap();
    let view = channel.sent().last().unwrap().1.clone();
    assert_eq!(channel.sent().len(), 2);
    assert_eq!(view.actions.len(), 1);
    assert!(
        channel
            .sent()
            .iter()
            .all(|(_, card)| card.title.starts_with("Pi ·"))
    );
}

#[tokio::test]
async fn resumed_bridge_reconciles_a_completion_missed_during_disconnect() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_history".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionStatusChanged {
            session_id: "thr_a".into(),
            status: SessionStatus::Offline,
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionResumed {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "after reconnect"))
        .await
        .unwrap();
    assert!(
        agent
            .calls()
            .iter()
            .any(|call| call.starts_with("start:thr_a:after reconnect")),
        "{:?}",
        agent.calls()
    );
}

#[tokio::test]
async fn unavailable_backend_does_not_block_healthy_sessions_and_recovers() {
    use agentix_core::{AgentKind, AgentRegistry, DeferredAgent};
    use std::sync::atomic::{AtomicBool, Ordering};
    let ready = Arc::new(AtomicBool::new(false));
    let mut fake = FakeAgent::new();
    fake.subagent = true;
    let source = Arc::new(fake);
    let gate = ready.clone();
    let deferred = DeferredAgent::new("Codex", "/tmp".into(), move || {
        let ready = gate.clone();
        let source = source.clone();
        async move {
            if ready.load(Ordering::Acquire) {
                Ok(source as Arc<dyn AgentAdapter>)
            } else {
                Err(AgentError::Unavailable("offline".into()))
            }
        }
    });
    let registry = AgentRegistry::new(vec![
        (AgentKind::Codex, Arc::new(deferred)),
        (AgentKind::Pi, Arc::new(FakeAgent::new())),
    ])
    .unwrap();
    let first = registry.list_sessions(None, 20).await.unwrap();
    assert!(
        first
            .sessions
            .iter()
            .all(|s| s.id.as_str().starts_with("pi:"))
    );
    assert!(!first.sessions.is_empty());
    ready.store(true, Ordering::Release);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if registry
                .list_sessions(None, 20)
                .await
                .unwrap()
                .sessions
                .iter()
                .any(|s| s.id.as_str() == "codex:thr_a")
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        registry
            .is_subagent(&SessionId::new("codex:thr_a"))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn registry_publishes_authoritative_titles_when_a_backend_reconnects() {
    use agentix_core::{AgentKind, AgentRegistry};
    let agent = Arc::new(FakeAgent::new());
    {
        let mut sessions = agent.sessions.lock().unwrap();
        sessions[0].name = Some("  Design review  ".into());
        sessions[1].name = Some("   ".into());
        sessions[1].preview = Some("Original prompt".into());
    }
    let registry = AgentRegistry::new(vec![(AgentKind::Codex, agent.clone())]).unwrap();
    let mut events = registry.subscribe();
    agent
        .events
        .send(AgentEvent::Connected { generation: 2 })
        .unwrap();

    for expected in [
        AgentEvent::SessionTitleChanged {
            session_id: "codex:thr_a".into(),
            title: "Design review".into(),
        },
        AgentEvent::SessionAvailable {
            session_id: "codex:thr_a".into(),
        },
        AgentEvent::SessionAvailable {
            session_id: "codex:thr_b".into(),
        },
    ] {
        let event = tokio::time::timeout(std::time::Duration::from_secs(1), events.recv())
            .await
            .expect("reconnect must publish session metadata")
            .unwrap();
        assert_eq!(event, expected);
    }
}

#[tokio::test]
async fn registry_replays_saved_lifecycle_interests_when_an_offline_backend_connects() {
    use agentix_core::{AgentKind, AgentRegistry, DeferredAgent};
    let ready = tokio_util::sync::CancellationToken::new();
    let agent = Arc::new(FakeAgent::new());
    let deferred = DeferredAgent::new("Codex", "/tmp".into(), {
        let agent = agent.clone();
        let ready = ready.clone();
        move || {
            let agent = agent.clone();
            let ready = ready.clone();
            async move {
                ready.cancelled().await;
                Ok(agent as Arc<dyn AgentAdapter>)
            }
        }
    });
    let registry = AgentRegistry::new(vec![(AgentKind::Codex, Arc::new(deferred))]).unwrap();
    let mut events = registry.subscribe();
    registry
        .watch_session_lifecycle(&SessionId::new("codex:thr_a"), true)
        .await;
    ready.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while !matches!(
            events.recv().await.unwrap(),
            AgentEvent::SessionAvailable { .. } | AgentEvent::SessionResumed { .. }
        ) {}
    })
    .await
    .expect("the deferred backend should connect");
    assert_eq!(
        *agent.lifecycle_watches.lock().unwrap(),
        [(SessionId::new("thr_a"), true)]
    );
}

#[tokio::test]
async fn registry_isolates_same_native_session_and_interaction_ids() {
    use agentix_core::{AgentKind, AgentRegistry, SessionKey};
    let pi = FakeAgent::new();
    let omp = FakeAgent::new();
    {
        let mut sessions = pi.sessions.lock().unwrap();
        sessions[0].name = None;
        sessions[0].preview = Some("Pi native preview".into());
    }
    let registry = AgentRegistry::new(vec![
        (AgentKind::Pi, Arc::new(pi.clone())),
        (AgentKind::Omp, Arc::new(omp.clone())),
    ])
    .unwrap();
    let page = registry.list_sessions(None, 20).await.unwrap();
    assert!(page.sessions.iter().any(|s| {
        s.name
            .as_deref()
            .is_some_and(|name| name.contains("Pi native preview"))
    }));
    assert_eq!(page.sessions.len(), 4);
    let ids: std::collections::HashSet<_> = page.sessions.iter().map(|s| &s.id).collect();
    assert_eq!(ids.len(), 4);
    assert!(registry.attach(&SessionId::new("thr_a")).await.is_err());
    let key = SessionKey::new(AgentKind::Pi, SessionId::new("thr_a")).encode();
    registry.attach(&key).await.unwrap();
    assert!(pi.calls.lock().unwrap().iter().any(|c| c.contains("thr_a")));
    assert!(omp.calls.lock().unwrap().is_empty());
    let mut events = registry.subscribe();
    pi.events
        .send(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn".into(),
            item_id: "item".into(),
            delta: "pi".into(),
        })
        .unwrap();
    let event = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.session_id(), Some(key.as_str()));
}

#[tokio::test]
async fn rmux_selects_backend_before_launch_and_keeps_chats_independent() {
    use agentix_core::{AgentKind, AgentRegistry};
    let codex = Arc::new(FakeAgent::new());
    let pi = Arc::new(FakeAgent::new());
    let registry = AgentRegistry::new(vec![
        (AgentKind::Codex, codex.clone()),
        (AgentKind::Pi, pi.clone()),
    ])
    .unwrap();
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(registry),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/rmux"))
        .await
        .unwrap();
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .actions
            .iter()
            .any(|a| a.label == "+ Session")
    );
    engine
        .handle_inbound(inbound("chat-a", "/rmux pi"))
        .await
        .unwrap();
    assert!(pi.calls().iter().any(|c| c == "mux-snapshot:auto"));
    assert!(codex.calls().iter().all(|c| c == "mux-snapshot:auto"));
    engine
        .handle_inbound(inbound("chat-b", "/rmux codex"))
        .await
        .unwrap();
    assert!(codex.calls().iter().any(|c| c == "mux-snapshot:auto"));
}

#[tokio::test]
async fn registry_workspace_routes_and_qualifies_native_results() {
    use agentix_core::{AgentKind, AgentRegistry};
    let codex = Arc::new(FakeAgent::new());
    let pi = Arc::new(FakeAgent::new());
    let registry = AgentRegistry::new(vec![
        (AgentKind::Codex, codex.clone()),
        (AgentKind::Pi, pi.clone()),
    ])
    .unwrap();
    let workspace = registry.workspace_for(Some(AgentKind::Pi)).unwrap();
    let result = workspace
        .mutate(MultiplexerMutation {
            target: agentix_core::MultiplexerTarget::NewSession {
                name: "test".into(),
                cwd: "/tmp".into(),
            },
            launch_agent: true,
        })
        .await
        .unwrap();
    assert_eq!(result.session.unwrap().id.as_str(), "pi:thr_mux_new");
    assert!(codex.calls().is_empty());
    assert_eq!(pi.calls().len(), 1);
    assert_eq!(
        workspace.snapshot().await.unwrap().unwrap().sessions[0].windows[0].panes[0]
            .agent_session
            .as_ref()
            .unwrap()
            .as_str(),
        "pi:thr_a"
    );
}

#[tokio::test]
async fn registry_rejects_duplicate_backends() {
    use agentix_core::{AgentKind, AgentRegistry};
    assert!(
        AgentRegistry::new(vec![
            (AgentKind::Pi, Arc::new(FakeAgent::new())),
            (AgentKind::Pi, Arc::new(FakeAgent::new())),
        ])
        .is_err()
    );
}

#[derive(Clone)]
struct FakeAgent {
    generation: Arc<std::sync::atomic::AtomicU64>,
    stalled_operation: Option<&'static str>,
    start_gate: Option<Arc<tokio::sync::Notify>>,
    attach_gate: Option<Arc<tokio::sync::Notify>>,
    history_gate: Option<Arc<tokio::sync::Notify>>,
    history_failures: Arc<Mutex<usize>>,
    history_panics: Option<&'static str>,
    unsubscribe_gate: Arc<Mutex<Option<Arc<tokio::sync::Notify>>>>,
    title_gate: Option<Arc<tokio::sync::Notify>>,
    next_list_gate: Arc<
        Mutex<
            Option<(
                tokio_util::sync::CancellationToken,
                tokio_util::sync::CancellationToken,
            )>,
        >,
    >,
    terminal_draft: Arc<Mutex<Option<String>>>,
    terminal_error: Arc<Mutex<Option<String>>>,
    snapshot: Arc<Mutex<MultiplexerSnapshot>>,
    refresh_count: Arc<std::sync::atomic::AtomicUsize>,
    calls: Arc<Mutex<Vec<String>>>,
    lifecycle_watches: Arc<Mutex<Vec<(SessionId, bool)>>>,
    interaction_decisions: Arc<Mutex<Vec<InteractionDecision>>>,
    history_cursors: Arc<Mutex<Vec<Option<String>>>>,
    history_result_cursors: Arc<Mutex<(Option<String>, Option<String>)>>,
    history_turns: Arc<Mutex<Vec<TurnSummary>>>,
    queued_prompts: Arc<Mutex<Vec<QueuedPrompt>>>,
    queue_supported: bool,
    read_only: bool,
    workspace_session_cwd: Option<String>,
    subagent: bool,
    sessions: Arc<Mutex<Vec<SessionSummary>>>,
    rejected_attachments: Arc<Mutex<Vec<SessionId>>>,
    unavailable_attachments: Arc<Mutex<Vec<SessionId>>>,
    uncertain_command: Option<String>,
    uncertain_start: Option<String>,
    start_failures: Arc<Mutex<usize>>,
    events: broadcast::Sender<AgentEvent>,
}

impl FakeAgent {
    fn new() -> Self {
        let (events, _) = broadcast::channel(32);
        Self {
            terminal_draft: Arc::default(),
            stalled_operation: None,
            generation: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            start_gate: None,
            attach_gate: None,
            history_gate: None,
            history_panics: None,
            history_failures: Arc::default(),
            unsubscribe_gate: Arc::default(),
            title_gate: None,
            next_list_gate: Arc::default(),
            terminal_error: Arc::default(),
            snapshot: Arc::new(Mutex::new(multiplexer_snapshot())),
            refresh_count: Arc::default(),
            calls: Arc::new(Mutex::new(Vec::new())),
            lifecycle_watches: Arc::default(),
            interaction_decisions: Arc::new(Mutex::new(Vec::new())),
            history_cursors: Arc::new(Mutex::new(Vec::new())),
            history_result_cursors: Arc::new(Mutex::new((Some("older".into()), None))),
            history_turns: Arc::new(Mutex::new(vec![TurnSummary {
                id: "turn_history".into(),
                status: TurnStatus::Completed,
                user_text: Some("previous question".into()),
                agent_text: Some("previous answer".into()),
                tools: vec![ToolSummary {
                    kind: "commandExecution".into(),
                    label: "cargo test --workspace".into(),
                    status: "completed".into(),
                }],
                items: Vec::new(),
            }])),
            queued_prompts: Arc::new(Mutex::new(Vec::new())),
            queue_supported: false,
            read_only: false,
            workspace_session_cwd: None,
            subagent: false,
            sessions: Arc::new(Mutex::new(
                [
                    ("thr_a", "Parser cleanup", "/work/parser"),
                    ("thr_b", "Daemon startup", "/work/daemon"),
                ]
                .into_iter()
                .map(|(id, name, cwd)| SessionSummary {
                    id: SessionId::new(id),
                    name: Some(name.into()),
                    preview: None,
                    cwd: Some(cwd.into()),
                    updated_at: Some(1),
                    status: SessionStatus::Idle,
                    terminal: None,
                })
                .collect(),
            )),
            rejected_attachments: Arc::new(Mutex::new(Vec::new())),
            unavailable_attachments: Arc::default(),
            uncertain_command: None,
            uncertain_start: None,
            start_failures: Arc::new(Mutex::new(0)),
            events,
        }
    }

    fn with_history(turns: Vec<TurnSummary>) -> Self {
        let agent = Self::new();
        *agent.history_turns.lock().unwrap() = turns;
        agent
    }

    fn with_sessions(sessions: Vec<SessionSummary>) -> Self {
        let agent = Self::new();
        *agent.sessions.lock().unwrap() = sessions;
        agent
    }

    fn with_history_cursors(older: Option<&str>, newer: Option<&str>) -> Self {
        let agent = Self::new();
        *agent.history_result_cursors.lock().unwrap() =
            (older.map(str::to_owned), newer.map(str::to_owned));
        agent
    }

    fn with_queue_support() -> Self {
        Self {
            queue_supported: true,
            ..Self::new()
        }
    }

    fn rejecting_attachment(session_id: &str) -> Self {
        let agent = Self::new();
        agent
            .rejected_attachments
            .lock()
            .unwrap()
            .push(SessionId::new(session_id));
        agent
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn history_cursors(&self) -> Vec<Option<String>> {
        self.history_cursors.lock().unwrap().clone()
    }

    fn interaction_decisions(&self) -> Vec<InteractionDecision> {
        self.interaction_decisions.lock().unwrap().clone()
    }

    fn fail_next_start(&self) {
        *self.start_failures.lock().unwrap() += 1;
    }
}

#[async_trait]
impl AgentAdapter for FakeAgent {
    async fn terminal_input(
        &self,
        _session: &SessionId,
        _new: bool,
        clear: Option<&str>,
    ) -> Result<Option<String>, AgentError> {
        if let Some(error) = self.terminal_error.lock().unwrap().clone() {
            return Err(AgentError::Rejected(error));
        }
        let mut draft = self.terminal_draft.lock().unwrap();
        if clear.is_some() && draft.as_deref() == clear {
            self.calls.lock().unwrap().push("clear-draft".into());
            *draft = None;
        }
        Ok(draft.clone())
    }
    async fn session_client_id(&self, _session: &SessionId) -> Option<String> {
        Some("host".into())
    }
    async fn refresh(&self) -> Result<(), AgentError> {
        self.refresh_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    fn display_name(&self) -> &'static str {
        "Codex"
    }

    fn queued_prompts(&self) -> Option<&dyn QueuedPromptPort> {
        self.queue_supported.then_some(self)
    }

    fn session_control(&self) -> Option<&dyn SessionControlPort> {
        Some(self)
    }

    fn workspace_runtime(&self) -> Option<&dyn WorkspaceRuntimePort> {
        Some(self)
    }

    async fn list_sessions(
        &self,
        _cursor: Option<String>,
        _limit: u32,
    ) -> Result<SessionPage, AgentError> {
        if let Some(gate) = &self.title_gate {
            self.calls.lock().unwrap().push("title_read".into());
            gate.notified().await;
        }
        if self.stalled_operation == Some("list") {
            std::future::pending::<()>().await;
        }
        let sessions = self.sessions.lock().unwrap().clone();
        let gate = self.next_list_gate.lock().unwrap().take();
        if let Some((entered, release)) = gate {
            entered.cancel();
            release.cancelled().await;
        }
        Ok(SessionPage {
            sessions,
            next_cursor: None,
        })
    }

    async fn is_subagent(&self, _session: &SessionId) -> Result<bool, AgentError> {
        Ok(self.subagent)
    }
    async fn is_read_only(&self, _session: &SessionId) -> bool {
        self.read_only
    }

    async fn read_history(
        &self,
        session_id: &SessionId,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<HistoryPage, AgentError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("history:{session_id}:{limit}"));
        if session_id.as_str() == "thr_b"
            && let Some(gate) = &self.history_gate
        {
            gate.notified().await;
        }
        assert!(self.history_panics.is_none(), "injected adapter panic");
        self.history_cursors.lock().unwrap().push(cursor);
        {
            let mut failures = self.history_failures.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err(AgentError::Protocol(
                    "history temporarily unavailable".into(),
                ));
            }
        }
        let turns = self.history_turns.lock().unwrap();
        let start = turns.len().saturating_sub(limit as usize);
        let (older_cursor, newer_cursor) = self.history_result_cursors.lock().unwrap().clone();
        Ok(HistoryPage {
            turns: turns[start..].to_vec(),
            older_cursor,
            newer_cursor,
        })
    }

    async fn watch_session_lifecycle(&self, session: &SessionId, exited: bool) {
        self.lifecycle_watches
            .lock()
            .unwrap()
            .push((session.clone(), exited));
    }

    async fn attach(&self, session_id: &SessionId) -> Result<(), AgentError> {
        if session_id.as_str() == "thr_b"
            && let Some(gate) = &self.attach_gate
        {
            gate.notified().await;
        }
        if self.stalled_operation == Some("attach") && session_id.as_str() == "thr_b" {
            std::future::pending::<()>().await;
        }

        self.calls
            .lock()
            .unwrap()
            .push(format!("attach:{session_id}"));
        if self
            .unavailable_attachments
            .lock()
            .unwrap()
            .contains(session_id)
        {
            return Err(AgentError::Unavailable("session bridge is offline".into()));
        }
        if self
            .rejected_attachments
            .lock()
            .unwrap()
            .contains(session_id)
        {
            return Err(AgentError::Rejected(format!(
                "session {session_id} is no longer running"
            )));
        }
        Ok(())
    }

    async fn supports_command(&self, session: &SessionId, command: &str) -> bool {
        self.calls
            .lock()
            .unwrap()
            .push(format!("supports_command:{session}:{command}"));
        if self.stalled_operation == Some("supports_command") {
            std::future::pending::<()>().await;
        }
        let capabilities = self.session_capabilities(session).await;
        agentix_core::SessionCapability::from_name(command)
            .is_some_and(|capability| capabilities.supports(capability))
    }

    async fn unsubscribe(&self, session_id: &SessionId) -> Result<(), AgentError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("unsubscribe:{session_id}"));
        let gate = self.unsubscribe_gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.notified().await;
        }
        Ok(())
    }

    async fn start_turn(&self, session_id: &SessionId, text: &str) -> Result<String, AgentError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("start:{session_id}:{text}"));
        if let Some(gate) = &self.start_gate {
            gate.notified().await;
        }
        if let Some(reason) = &self.uncertain_start {
            return Err(AgentError::Uncertain(reason.clone()));
        }
        let mut failures = self.start_failures.lock().unwrap();
        if *failures > 0 {
            *failures -= 1;
            return Err(AgentError::Unavailable("temporary failure".into()));
        }
        Ok("turn_new".into())
    }

    async fn steer(
        &self,
        session_id: &SessionId,
        expected_turn_id: &str,
        text: &str,
    ) -> Result<String, AgentError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("steer:{session_id}:{expected_turn_id}:{text}"));
        Ok(expected_turn_id.into())
    }

    async fn interrupt(&self, session_id: &SessionId, turn_id: &str) -> Result<(), AgentError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("stop:{session_id}:{turn_id}"));
        Ok(())
    }

    async fn resolve_interaction(&self, decision: InteractionDecision) -> Result<(), AgentError> {
        self.interaction_decisions.lock().unwrap().push(decision);
        Ok(())
    }

    fn subscribe(&self) -> broadcast::Receiver<AgentEvent> {
        self.events.subscribe()
    }

    fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::Acquire)
    }
}

#[async_trait]
impl QueuedPromptPort for FakeAgent {
    async fn queue_prompt(
        &self,
        session_id: &SessionId,
        text: &str,
        _client_message_id: &str,
    ) -> Result<QueuedPrompt, AgentError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("queue:{session_id}:{text}"));
        let mut queued = self.queued_prompts.lock().unwrap();
        let prompt = QueuedPrompt {
            id: format!("queued_{}", queued.len() + 1),
            text: text.to_owned(),
        };
        queued.push(prompt.clone());
        Ok(prompt)
    }

    async fn list_queued_prompts(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<QueuedPrompt>, AgentError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("queue-list:{session_id}"));
        Ok(self.queued_prompts.lock().unwrap().clone())
    }
}

#[async_trait]
impl WorkspaceRuntimePort for FakeAgent {
    fn default_directory(&self) -> String {
        "/work/multiplexer".into()
    }

    async fn resolve_directory(&self, input: &str, base: &str) -> Result<String, AgentError> {
        if input.contains("missing") || input.is_empty() {
            return Err(AgentError::Rejected("missing directory".into()));
        }
        Ok(if input == "~" {
            self.default_directory()
        } else if input.starts_with('/') {
            input.into()
        } else {
            format!("{base}/{input}")
        })
    }
    async fn list_directories(
        &self,
        directory: &str,
        page: usize,
        _hidden: bool,
    ) -> Result<agentix_core::WorkspaceDirectoryPage, AgentError> {
        Ok(agentix_core::WorkspaceDirectoryPage {
            directory: directory.into(),
            parent: Some("/".into()),
            entries: ["child", "HOME"]
                .into_iter()
                .map(|name| agentix_core::WorkspaceDirectoryEntry {
                    name: name.into(),
                    path: format!("{directory}/{name}"),
                })
                .collect(),
            page,
            pages: 2,
        })
    }

    async fn snapshot(&self) -> Result<Option<MultiplexerSnapshot>, AgentError> {
        self.calls.lock().unwrap().push("mux-snapshot:auto".into());
        Ok(Some(self.snapshot.lock().unwrap().clone()))
    }

    async fn mutate(
        &self,
        mutation: MultiplexerMutation,
    ) -> Result<MultiplexerMutationResult, AgentError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("mux-mutate:{mutation:?}"));
        Ok(MultiplexerMutationResult {
            pane_id: match &mutation.target {
                agentix_core::MultiplexerTarget::ExistingPane { pane_id } => pane_id.clone(),
                _ => "%new".into(),
            },
            message: if mutation.launch_agent {
                "Codex started in the target pane.".into()
            } else {
                "Shell created.".into()
            },
            session: mutation.launch_agent.then(|| SessionSummary {
                id: SessionId::new("thr_mux_new"),
                name: None,
                preview: None,
                cwd: Some(
                    self.workspace_session_cwd
                        .clone()
                        .unwrap_or_else(|| "/work/new".into()),
                ),
                updated_at: Some(2),
                status: SessionStatus::Idle,
                terminal: None,
            }),
        })
    }
}

#[async_trait]
impl SessionControlPort for FakeAgent {
    async fn run_session_command(
        &self,
        session_id: &SessionId,
        command: SessionCommand,
    ) -> Result<SessionCommandResult, AgentError> {
        if self.stalled_operation == Some("new") && matches!(command, SessionCommand::New) {
            std::future::pending::<()>().await;
        }
        self.calls
            .lock()
            .unwrap()
            .push(format!("command:{session_id}:{command:?}"));
        if let Some(reason) = &self.uncertain_command {
            return Err(AgentError::Uncertain(reason.clone()));
        }
        let replacement_session = match command {
            SessionCommand::Fork => Some(SessionSummary {
                id: SessionId::new("thr_fork"),
                name: Some("Parser cleanup (fork)".into()),
                preview: None,
                cwd: Some("/work/parser".into()),
                updated_at: Some(2),
                status: SessionStatus::Idle,
                terminal: None,
            }),
            _ => None,
        };
        Ok(SessionCommandResult {
            title: "Codex command".into(),
            body: format!("Executed {command:?}"),
            replacement_session,
            active_turn: matches!(command, SessionCommand::Review).then(|| "turn_review".into()),
            choices: match command {
                SessionCommand::Model(None) => vec![
                    SessionCommandChoice::new(
                        "GPT-5.6",
                        SessionCommand::Model(Some("gpt-5.6".into())),
                    ),
                    SessionCommandChoice::new(
                        "GPT-5.6 Terra",
                        SessionCommand::Model(Some("gpt-5.6-terra".into())),
                    ),
                ],
                SessionCommand::Reasoning(None) => vec![
                    SessionCommandChoice::new(
                        "Medium",
                        SessionCommand::Reasoning(Some("medium".into())),
                    ),
                    SessionCommandChoice::new(
                        "High",
                        SessionCommand::Reasoning(Some("high".into())),
                    ),
                ],
                _ => Vec::new(),
            },
        })
    }
}

#[derive(Clone, Default)]
struct FakeChannel {
    topic_channel: Option<ChannelKind>,
    legacy_direct_chats: HashSet<ConversationRef>,
    removed_lifecycle_owners: HashSet<String>,
    bot_identity: Option<String>,
    fail_identity: bool,
    channel_kind: Option<ChannelKind>,
    streaming_interval: Option<std::time::Duration>,
    sent: Arc<Mutex<Vec<(ConversationRef, OutboundView)>>>,
    updated: Arc<Mutex<Vec<(MessageRef, OutboundView)>>>,
    disabled_actions: Arc<Mutex<Vec<MessageRef>>>,
    fail_disable_message: Arc<Mutex<Option<String>>>,
    messages: Arc<Mutex<HashMap<MessageRef, OutboundView>>>,
    topic_root_reads: Arc<Mutex<Vec<MessageRef>>>,
    next_topic_root_read_gate: Arc<
        Mutex<
            Option<(
                tokio_util::sync::CancellationToken,
                tokio_util::sync::CancellationToken,
            )>,
        >,
    >,
    session_commands: Arc<Mutex<Vec<(ConversationRef, bool)>>>,
    menus: Arc<Mutex<Vec<CommandMenu>>>,
    synced_menus: Arc<Mutex<Vec<CommandMenu>>>,
    skip_native_menu_sync: bool,
    fail_menu_updates: Arc<Mutex<bool>>,
    task_send_failures: Arc<Mutex<usize>>,
    command_send_failures: Arc<Mutex<usize>>,
    queue_send_failures: Arc<Mutex<usize>>,
    next_update_failures: Arc<Mutex<usize>>,
    next_send_failures: Arc<Mutex<usize>>,
    require_exit_notice_before_update: Arc<Mutex<bool>>,
    stall_updates: Arc<Mutex<bool>>,
    reject_unchanged_updates: bool,
    next_send_gate: Arc<
        Mutex<
            Option<(
                tokio_util::sync::CancellationToken,
                tokio_util::sync::CancellationToken,
            )>,
        >,
    >,
    next_menu_gate: Arc<
        Mutex<
            Option<(
                tokio_util::sync::CancellationToken,
                tokio_util::sync::CancellationToken,
            )>,
        >,
    >,
}

impl FakeChannel {
    fn sent(&self) -> Vec<(ConversationRef, OutboundView)> {
        self.sent.lock().unwrap().clone()
    }

    fn updated(&self) -> Vec<(MessageRef, OutboundView)> {
        self.updated.lock().unwrap().clone()
    }

    fn disabled_actions(&self) -> Vec<MessageRef> {
        self.disabled_actions.lock().unwrap().clone()
    }

    fn session_commands(&self) -> Vec<(ConversationRef, bool)> {
        self.session_commands.lock().unwrap().clone()
    }

    fn fail_menu_updates(&self) {
        *self.fail_menu_updates.lock().unwrap() = true;
    }
}

#[async_trait]
impl ChannelAdapter for FakeChannel {
    async fn accepts_lifecycle_recipient(&self, owner_id: &str) -> bool {
        !self.removed_lifecycle_owners.contains(owner_id)
    }

    async fn is_direct_chat(
        &self,
        conversation: &ConversationRef,
        _owner_id: Option<&str>,
    ) -> Result<bool, ChannelError> {
        Ok(self.legacy_direct_chats.contains(conversation))
    }

    async fn topic_link(&self, topic: &ConversationRef) -> Result<Option<String>, ChannelError> {
        Ok(topic
            .topic_parts()
            .map(|(_, root)| format!("https://example.test/topic/{root}")))
    }

    async fn existing_topic_root(
        &self,
        parent: &ConversationRef,
        root: &str,
    ) -> Result<Option<OutboundView>, ChannelError> {
        let message = MessageRef::new(parent.clone(), root);
        let view = self.messages.lock().unwrap().get(&message).cloned();
        self.topic_root_reads.lock().unwrap().push(message);
        let gate = self.next_topic_root_read_gate.lock().unwrap().take();
        if let Some((entered, release)) = gate {
            entered.cancel();
            release.cancelled().await;
        }
        Ok(view)
    }

    fn supports_session_topics(&self, chat: &ConversationRef) -> bool {
        self.topic_channel == Some(chat.channel)
    }
    async fn identity(&self) -> Result<Option<String>, ChannelError> {
        if self.fail_identity {
            return Err(ChannelError::Transport("identity unavailable".into()));
        }
        Ok(self.bot_identity.clone())
    }

    fn streaming_update_interval(&self) -> std::time::Duration {
        self.streaming_interval
            .unwrap_or(std::time::Duration::from_secs(1))
    }

    fn kind(&self) -> ChannelKind {
        self.topic_channel
            .or(self.channel_kind)
            .unwrap_or(ChannelKind::Telegram)
    }

    async fn send(
        &self,
        conversation: &ConversationRef,
        view: &OutboundView,
    ) -> Result<MessageRef, ChannelError> {
        let gate = self.next_send_gate.lock().unwrap().take();
        if let Some((entered, release)) = gate {
            entered.cancel();
            release.cancelled().await;
        }
        {
            let mut failures = self.next_send_failures.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err(ChannelError::Rejected("injected send failure".into()));
            }
        }
        if view.title == "Codex command" || view.title.ends_with(" · Command failed") {
            let mut failures = self.command_send_failures.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err(ChannelError::Transport(
                    "injected command notice failure".into(),
                ));
            }
        }
        if view.title.ends_with(" · Queued") {
            let mut failures = self.queue_send_failures.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err(ChannelError::Transport(
                    "injected queue notice failure".into(),
                ));
            }
        }
        if view.title == "Task update" {
            let mut failures = self.task_send_failures.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err(ChannelError::Transport(
                    "injected task delivery failure".into(),
                ));
            }
        }
        self.sent
            .lock()
            .unwrap()
            .push((conversation.clone(), view.clone()));
        let message = MessageRef::new(conversation.clone(), format!("m{}", self.sent().len()));
        self.messages
            .lock()
            .unwrap()
            .insert(message.clone(), view.clone());
        Ok(message)
    }

    async fn delete_message(&self, message: &MessageRef) -> Result<(), ChannelError> {
        self.messages.lock().unwrap().remove(message);
        Ok(())
    }

    async fn update(
        &self,
        conversation: &ConversationRef,
        message: &MessageRef,
        view: &OutboundView,
    ) -> Result<(), ChannelError> {
        if *self.stall_updates.lock().unwrap() {
            std::future::pending::<()>().await;
        }
        if *self.require_exit_notice_before_update.lock().unwrap() {
            assert!(
                self.sent()
                    .iter()
                    .any(|(_, view)| view.title == "Codex session exited"),
                "exit notification must precede card updates"
            );
        }
        {
            let mut failures = self.next_update_failures.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err(ChannelError::Transport("injected update failure".into()));
            }
        }
        if self.reject_unchanged_updates && self.messages.lock().unwrap().get(message) == Some(view)
        {
            return Err(ChannelError::Transport("message is not modified".into()));
        }
        self.messages
            .lock()
            .unwrap()
            .insert(message.clone(), view.clone());
        self.updated
            .lock()
            .unwrap()
            .push((message.clone(), view.clone()));
        self.sent
            .lock()
            .unwrap()
            .push((conversation.clone(), view.clone()));
        Ok(())
    }

    async fn disable_actions(&self, message: &MessageRef) -> Result<(), ChannelError> {
        self.disabled_actions.lock().unwrap().push(message.clone());
        if self.fail_disable_message.lock().unwrap().as_deref() == Some(&message.message_id) {
            return Err(ChannelError::Transport(
                "injected action cleanup failure".into(),
            ));
        }
        Ok(())
    }

    fn supports_command_menu_sync(&self) -> bool {
        !self.skip_native_menu_sync
    }

    async fn sync_command_menu(
        &self,
        conversation: &ConversationRef,
        menu: &CommandMenu,
    ) -> Result<(), ChannelError> {
        self.synced_menus.lock().unwrap().push(menu.clone());
        if self.kind() == ChannelKind::Telegram {
            self.set_command_menu(conversation, menu).await?;
        }
        Ok(())
    }

    async fn set_command_menu(
        &self,
        conversation: &ConversationRef,
        menu: &CommandMenu,
    ) -> Result<(), ChannelError> {
        let gate = self.next_menu_gate.lock().unwrap().take();
        if let Some((entered, release)) = gate {
            entered.cancel();
            release.cancelled().await;
        }
        if *self.fail_menu_updates.lock().unwrap() {
            return Err(ChannelError::Transport("temporary menu failure".into()));
        }
        self.menus.lock().unwrap().push(menu.clone());
        self.session_commands.lock().unwrap().push((
            conversation.clone(),
            menu.commands
                .iter()
                .any(|command| command.name == "current"),
        ));
        Ok(())
    }
}

fn inbound(chat: &str, text: &str) -> InboundEnvelope {
    InboundEnvelope::text(
        format!("event-{chat}-{text}"),
        ConversationRef::new(ChannelKind::Telegram, chat),
        "owner",
        text,
    )
}

fn inbound_as(chat: &str, owner: &str, text: &str) -> InboundEnvelope {
    InboundEnvelope::text(
        format!("event-{chat}-{owner}-{text}"),
        ConversationRef::new(ChannelKind::Telegram, chat),
        owner,
        text,
    )
}

async fn task_fixture() -> (tempfile::TempDir, Arc<agentix_task::Service>, String) {
    task_fixture_in_session(None).await
}

async fn task_fixture_in_session(
    original_session: Option<&str>,
) -> (tempfile::TempDir, Arc<agentix_task::Service>, String) {
    use agentix_task::{Config, DocumentConfig, Service, StorageConfig, WriteOptions};
    use serde_json::json;
    let dir = tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".obsidian")).unwrap();
    let service = Arc::new(
        Service::open(Config {
            tracking: agentix_task::TrackingConfig::default(),
            schema_version: 1,
            storage: StorageConfig {
                path: dir.path().join("tasks.sqlite3"),
            },
            documents: DocumentConfig {
                root: dir.path().to_owned(),
                directory: "docs".into(),
                archive_directory: "Archived Projects".into(),
            },
        })
        .await
        .unwrap(),
    );
    let project = service
        .execute(
            json!({"command":"project.register","root":dir.path(),"name":"demo"}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    let job = service
        .execute(
            json!({"command":"job.create","project":project["id"],"title":"Task board","goal":"Ship"}),
            WriteOptions { session_ref: original_session.map(str::to_owned), ..WriteOptions::default() },
        )
        .await
        .unwrap()
        .result;
    let task = service
        .execute(
            json!({"command":"task.add","job":job["id"],"title":"Implement task board"}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    let id = task["id"].as_str().unwrap().to_owned();
    service
        .execute(
            json!({"command":"task.claim","task":id,"executor":"agent:codex","session":"thr_a"}),
            WriteOptions::default(),
        )
        .await
        .unwrap();
    service
        .execute(
            json!({"command":"plan.create","task":id,"body":"# Plan"}),
            task_write_options(&service, &id).await,
        )
        .await
        .unwrap();
    service
        .execute(
            json!({"command":"task.start","task":id}),
            task_write_options(&service, &id).await,
        )
        .await
        .unwrap();
    (dir, service, id)
}

#[tokio::test]
async fn qualified_task_sessions_use_native_ids_and_filter_host() {
    use agentix_task::BrowseScope;
    let (_dir, service, _) = task_fixture().await;
    let codex = service
        .store()
        .browse_snapshot(BrowseScope::Session("codex:thr_a"))
        .await
        .unwrap();
    assert_eq!(codex.jobs.len(), 1);
    let pi = service
        .store()
        .browse_snapshot(BrowseScope::Session("pi:thr_a"))
        .await
        .unwrap();
    assert!(pi.jobs.is_empty());
    let page = service
        .store()
        .session_job_page("codex:thr_a", 0, 6)
        .await
        .unwrap();
    assert_eq!(page.jobs.len(), 1);
}

#[tokio::test]
async fn qualified_session_exit_blocks_only_its_native_tasks() {
    let (_dir, service, _) = task_fixture().await;
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![],
    )
    .with_task_board(service.clone());
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "pi:thr_a".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        service.store().snapshot().await.unwrap().tasks[0].status,
        agentix_task::TaskStatus::InProgress
    );
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "codex:thr_a".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        service.store().snapshot().await.unwrap().tasks[0].status,
        agentix_task::TaskStatus::Blocked
    );
}

#[tokio::test]
async fn task_buttons_follow_claim_plan_start_done_phases() {
    use agentix_task::WriteOptions;
    use serde_json::json;
    let (_dir, service, existing) = task_fixture().await;
    service
        .execute(
            json!({"command":"task.release","task":existing,"reason":"another task"}),
            task_write_options(&service, &existing).await,
        )
        .await
        .unwrap();
    let job = service.store().snapshot().await.unwrap().jobs[0].id.clone();
    let task = service
        .execute(
            json!({"command":"task.add","job":job,"title":"Unplanned"}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    let id = task["id"].as_str().unwrap();
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_task_board(service.clone());
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let claim = task_button(&engine, &channel, id, "Claim").await;
    engine
        .handle_inbound(InboundEnvelope::action(
            "claim-unplanned",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            claim,
        ))
        .await
        .unwrap();
    let view = channel.sent().last().unwrap().1.clone();
    assert!(view.body.contains("Planning"));
    assert!(
        !view
            .actions
            .iter()
            .any(|a| matches!(a.label.as_str(), "Done" | "Start"))
    );
    service
        .execute(
            json!({"command":"plan.create","task":id,"body":"# Plan"}),
            task_write_options(&service, id).await,
        )
        .await
        .unwrap();
    let start = task_button(&engine, &channel, id, "Start").await;
    assert!(
        !channel
            .sent()
            .last()
            .unwrap()
            .1
            .actions
            .iter()
            .any(|a| a.label == "Done")
    );
    engine
        .handle_inbound(InboundEnvelope::action(
            "start-planned",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            start,
        ))
        .await
        .unwrap();
    let view = channel.sent().last().unwrap().1.clone();
    assert!(view.body.contains("Executing"));
    assert!(view.actions.iter().any(|a| a.label == "Done"));
    assert!(!view.actions.iter().any(|a| a.label == "Start"));
}

#[tokio::test]
async fn task_board_commands_reasons_and_notifications_follow_bound_session() {
    let (_dir, service, id) = task_fixture().await;
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_task_board(service.clone());
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-b", "/attach thr_b"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/jobs"))
        .await
        .unwrap();
    assert!(channel.sent().last().unwrap().1.body.contains("Task board"));
    engine
        .handle_inbound(inbound("chat-a", &format!("/task {id}")))
        .await
        .unwrap();
    let view = channel.sent().last().unwrap().1.clone();
    let block = view
        .actions
        .iter()
        .find(|a| a.label == "Block")
        .unwrap()
        .token
        .clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "task-block",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            block,
        ))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "Need upstream API"))
        .await
        .unwrap();
    let task = &service.store().snapshot().await.unwrap().tasks[0];
    assert_eq!(task.status.to_string(), "BLOCKED");
    assert_eq!(task.reason.as_deref(), Some("Need upstream API"));
    refresh_and_deliver_tasks(&engine).await.unwrap();
    let notifications: Vec<_> = channel
        .sent()
        .into_iter()
        .filter(|(_, v)| v.title == "Task update")
        .collect();
    assert_eq!(notifications.len(), 1);
    assert_eq!(notifications[0].0.conversation_id, "chat-a");
    assert_eq!(
        notifications[0].1.body,
        "**Task:** Implement task board\n**Status:** In progress → Blocked\n**Reason:** Need upstream API"
    );
    let count = channel.sent().len();
    refresh_and_deliver_tasks(&engine).await.unwrap();
    assert_eq!(channel.sent().len(), count);
}

#[tokio::test]
async fn missing_task_plan_resumes_planning_without_interrupting_session_lifecycle() {
    let (dir, service, _id) = task_fixture().await;
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel],
    )
    .with_task_board(service.clone());
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    let plan = service.store().snapshot().await.unwrap().plans[0].clone();
    std::fs::rename(
        service.config().output_dir().join(plan.path),
        dir.path().join("moved-plan.md"),
    )
    .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionResumed {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        service.store().snapshot().await.unwrap().tasks[0].phase,
        Some(agentix_task::TaskPhase::Planning)
    );
}

#[tokio::test]
async fn task_board_actions_reject_other_sessions_and_exited_session_buttons() {
    let (_dir, service, id) = task_fixture().await;
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_task_board(service.clone());
    engine
        .handle_inbound(inbound("chat-b", "/attach thr_b"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-b", &format!("/task {id}")))
        .await
        .unwrap();
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .actions
            .iter()
            .all(|a| a.label == "Job")
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", &format!("/task {id}")))
        .await
        .unwrap();
    let token = channel
        .sent()
        .last()
        .unwrap()
        .1
        .actions
        .iter()
        .find(|a| a.label == "Done")
        .unwrap()
        .token
        .clone();
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        service.store().snapshot().await.unwrap().tasks[0]
            .status
            .to_string(),
        "BLOCKED"
    );
    let result = engine
        .handle_inbound(InboundEnvelope::action(
            "old-task-button",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            token,
        ))
        .await;
    assert!(result.is_err());
    engine
        .handle_agent_event(AgentEvent::SessionResumed {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        service.store().snapshot().await.unwrap().tasks[0]
            .status
            .to_string(),
        "IN_PROGRESS"
    );
}

async fn task_write_options(
    service: &agentix_task::Service,
    id: &str,
) -> agentix_task::WriteOptions {
    let state = service.store().snapshot().await.unwrap();
    let lease = state.leases.iter().find(|l| l.task_id == id).unwrap();
    agentix_task::WriteOptions {
        actor_ref: "agent:test".into(),
        session_ref: Some(lease.session_ref.clone()),
        lease_token: Some(lease.token.clone()),
        ..agentix_task::WriteOptions::default()
    }
}

async fn task_button(engine: &Engine, channel: &FakeChannel, id: &str, label: &str) -> String {
    engine
        .handle_inbound(InboundEnvelope::text(
            uuid::Uuid::new_v4().to_string(),
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            format!("/task {id}"),
        ))
        .await
        .unwrap();
    channel
        .sent()
        .last()
        .unwrap()
        .1
        .actions
        .iter()
        .find(|a| a.label == label)
        .unwrap()
        .token
        .clone()
}

#[tokio::test]
async fn task_revision_change_rejects_button_without_changing_session_or_lease() {
    let (_dir, service, id) = task_fixture().await;
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_task_board(service.clone());
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let token = task_button(&engine, &channel, &id, "Done").await;
    let options = task_write_options(&service, &id).await;
    service
        .execute(
            serde_json::json!({"command":"task.update","task":id,"title":"Concurrent update"}),
            options.clone(),
        )
        .await
        .unwrap();
    let error = engine
        .handle_inbound(InboundEnvelope::action(
            "stale-task-revision",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            token,
        ))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("revision"), "{error}");
    let state = service.store().snapshot().await.unwrap();
    assert_eq!(state.tasks[0].status, agentix_task::TaskStatus::InProgress);
    assert_eq!(Some(&state.leases[0].token), options.lease_token.as_ref());
}

#[tokio::test]
async fn task_wait_fail_and_job_completion_notify_only_the_bound_session() {
    for (button, body, status) in [
        (
            "Wait",
            "**Task:** Implement task board\n**Status:** In progress → Waiting user\n**Reason:** Specific acceptance reason",
            "WAITING_USER",
        ),
        (
            "Fail",
            "**Task:** Implement task board\n**Status:** In progress → Failed\n**Reason:** Specific acceptance reason",
            "FAILED",
        ),
        (
            "Done",
            "**Job:** Task board\n**Status:** Active → Pending review",
            "DONE",
        ),
    ] {
        let (_dir, service, id) = task_fixture().await;
        let channel = Arc::new(FakeChannel::default());
        let engine = Engine::new(
            Arc::new(FakeAgent::new()),
            SqliteState::in_memory().await.unwrap(),
            vec![channel.clone()],
        )
        .with_task_board(service.clone());
        engine
            .handle_inbound(inbound("chat-a", "/attach thr_a"))
            .await
            .unwrap();
        engine
            .handle_inbound(inbound("chat-b", "/attach thr_b"))
            .await
            .unwrap();
        let token = task_button(&engine, &channel, &id, button).await;
        engine
            .handle_inbound(InboundEnvelope::action(
                "task-action",
                ConversationRef::new(ChannelKind::Telegram, "chat-a"),
                "owner",
                token,
            ))
            .await
            .unwrap();
        if button != "Done" {
            engine
                .handle_inbound(inbound("chat-a", "Specific acceptance reason"))
                .await
                .unwrap();
        }
        assert_eq!(
            service.store().snapshot().await.unwrap().tasks[0]
                .status
                .to_string(),
            status
        );
        refresh_and_deliver_tasks(&engine).await.unwrap();
        let messages: Vec<_> = channel
            .sent()
            .into_iter()
            .filter(|(_, v)| v.title == "Task update")
            .collect();
        assert_eq!(messages.len(), 1, "{button}");
        assert_eq!(messages[0].0.conversation_id, "chat-a");
        assert_eq!(messages[0].1.body, body);
        refresh_and_deliver_tasks(&engine).await.unwrap();
        assert_eq!(
            channel
                .sent()
                .iter()
                .filter(|(_, v)| v.title == "Task update")
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn qualified_task_update_reaches_an_exited_topic_without_a_live_binding() {
    let (_dir, service, id) = task_fixture().await;
    let state = SqliteState::in_memory().await.unwrap();
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..Default::default()
    });
    let agent = Arc::new(
        agentix_core::AgentRegistry::new(vec![
            (
                agentix_core::AgentKind::Pi,
                Arc::new(FakeAgent::new()) as Arc<dyn AgentAdapter>,
            ),
            (
                agentix_core::AgentKind::Codex,
                Arc::new(FakeAgent::new()) as Arc<dyn AgentAdapter>,
            ),
        ])
        .unwrap(),
    );
    let engine =
        Engine::new(agent, state.clone(), vec![channel.clone()]).with_task_board(service.clone());
    let chat = ConversationRef::new(ChannelKind::Slack, "T:C");
    state.save_conversation_owner(&chat, "owner").await.unwrap();
    let pi = SessionId::new("pi:thr_a");
    let codex = SessionId::new("codex:thr_a");
    for (session, root) in [(&pi, "pi-root"), (&codex, "codex-root")] {
        state
            .save_session_topic(&chat, session, root)
            .await
            .unwrap();
    }
    state.update_topic_lifecycle(&codex, true).await.unwrap();

    let mut options = task_write_options(&service, &id).await;
    options.actor_ref = "agent:codex".into();
    service.execute(
        serde_json::json!({"command":"task.wait","task":id,"reason":"Waiting within the Codex topic"}),
        options,
    ).await.unwrap();
    refresh_and_deliver_tasks(&engine).await.unwrap();
    let deliveries: Vec<_> = channel
        .sent()
        .into_iter()
        .filter(|(_, card)| card.title == "Task update")
        .collect();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].0, chat.with_topic_root("codex-root"));
    assert_eq!(
        state
            .session_topics_for_session(&codex)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn unqualified_task_update_uses_the_only_saved_topic_when_its_backend_lists_no_sessions() {
    let (_dir, service, id) = task_fixture().await;
    let state = SqliteState::in_memory().await.unwrap();
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..Default::default()
    });
    let offline = Arc::new(FakeAgent::new());
    offline.sessions.lock().unwrap().clear();
    let agent = Arc::new(
        agentix_core::AgentRegistry::new(vec![
            (
                agentix_core::AgentKind::Codex,
                offline.clone() as Arc<dyn AgentAdapter>,
            ),
            (
                agentix_core::AgentKind::Pi,
                offline as Arc<dyn AgentAdapter>,
            ),
        ])
        .unwrap(),
    );
    let chat = ConversationRef::new(ChannelKind::Slack, "T:known");
    let revoked = ConversationRef::new(ChannelKind::Slack, "T:unknown-owner");
    let session = SessionId::new("codex:thr_a");
    state.save_conversation_owner(&chat, "owner").await.unwrap();
    for (parent, root) in [(&chat, "known-root"), (&revoked, "skip-root")] {
        state
            .save_session_topic(parent, &session, root)
            .await
            .unwrap();
    }
    state.update_topic_lifecycle(&session, true).await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]).with_task_board(service.clone());
    service
        .execute(
            serde_json::json!({"command":"task.wait","task":id,"reason":"Offline task update"}),
            task_write_options(&service, &id).await,
        )
        .await
        .unwrap();
    refresh_and_deliver_tasks(&engine).await.unwrap();
    let deliveries: Vec<_> = channel
        .sent()
        .into_iter()
        .filter(|(_, card)| card.title == "Task update")
        .collect();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].0, chat.with_topic_root("known-root"));
}

#[tokio::test]
async fn task_update_uses_saved_flat_binding_only_while_it_still_names_the_session() {
    for reassigned in [false, true] {
        let (_dir, service, id) = task_fixture().await;
        let state = SqliteState::in_memory().await.unwrap();
        let channel = Arc::new(FakeChannel::default());
        let chat = ConversationRef::new(ChannelKind::Telegram, "legacy-group");
        state.save_conversation_owner(&chat, "owner").await.unwrap();
        state.attach(&chat, &SessionId::new("thr_a")).await.unwrap();
        if reassigned {
            state.attach(&chat, &SessionId::new("thr_b")).await.unwrap();
        }
        let engine = Engine::new(Arc::new(FakeAgent::new()), state, vec![channel.clone()])
            .with_task_board(service.clone());
        service
            .execute(
                serde_json::json!({"command":"task.wait","task":id,"reason":"Saved binding"}),
                task_write_options(&service, &id).await,
            )
            .await
            .unwrap();
        refresh_and_deliver_tasks(&engine).await.unwrap();
        let deliveries: Vec<_> = channel
            .sent()
            .into_iter()
            .filter(|(_, card)| card.title == "Task update")
            .map(|(destination, _)| destination)
            .collect();
        if reassigned {
            assert!(deliveries.is_empty());
        } else {
            assert_eq!(deliveries, [chat]);
        }
    }
}

#[tokio::test]
async fn task_refresh_persists_notifications_without_waiting_for_im_delivery() {
    let (_dir, service, id) = task_fixture().await;
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        state.clone(),
        vec![channel.clone()],
    )
    .with_task_board(service.clone());
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    service
        .execute(
            serde_json::json!({"command":"task.wait","task":id,"reason":"durable"}),
            task_write_options(&service, &id).await,
        )
        .await
        .unwrap();
    *channel.task_send_failures.lock().unwrap() = 1;
    engine.refresh_task_board().await.unwrap();
    assert!(
        !channel
            .sent()
            .iter()
            .any(|(_, view)| view.title == "Task update")
    );
    assert_eq!(
        state.notification_cursor("default", 0).await.unwrap(),
        service.store().latest_sequence().await.unwrap()
    );
    let deliveries = engine.claim_task_notifications(10).await.unwrap();
    assert_eq!(deliveries.len(), 1);
    assert!(
        engine
            .deliver_task_notification(deliveries.into_iter().next().unwrap())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn task_notification_send_failure_retries_after_restart_and_persists_cursor() {
    let (dir, service, id) = task_fixture().await;
    let path = dir.path().join("runtime.sqlite3");
    let channel = Arc::new(FakeChannel::default());
    let runtime_state = SqliteState::open(&path).await.unwrap();
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        runtime_state.clone(),
        vec![channel.clone()],
    )
    .with_task_board(service.clone())
    .with_task_consumer("restart-test".into());
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-b", "/attach thr_b"))
        .await
        .unwrap();
    refresh_and_deliver_tasks(&engine).await.unwrap();
    service
        .execute(
            serde_json::json!({"command":"task.wait","task":id,"reason":"Notify after restart"}),
            task_write_options(&service, &id).await,
        )
        .await
        .unwrap();
    *channel.task_send_failures.lock().unwrap() = 1;
    assert!(refresh_and_deliver_tasks(&engine).await.is_err());
    assert!(!channel.sent().iter().any(|(_, v)| v.title == "Task update"));
    let cursor = runtime_state
        .notification_cursor("restart-test", 0)
        .await
        .unwrap();
    assert_eq!(cursor, service.store().latest_sequence().await.unwrap());
    drop(engine);
    let reopened = Arc::new(
        agentix_task::Service::open(service.config().clone())
            .await
            .unwrap(),
    );
    let channel = Arc::new(FakeChannel::default());
    let runtime_state = SqliteState::open(&path).await.unwrap();
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        runtime_state.clone(),
        vec![channel.clone()],
    )
    .with_task_board(reopened.clone())
    .with_task_consumer("restart-test".into());
    engine.restore_bindings().await.unwrap();
    let retry_at = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap()
        + 2;
    for notification in runtime_state
        .claim_notifications("restart-test", retry_at, 60, 32)
        .await
        .unwrap()
    {
        engine
            .deliver_task_notification(notification)
            .await
            .unwrap();
    }
    refresh_and_deliver_tasks(&engine).await.unwrap();
    let sent: Vec<_> = channel
        .sent()
        .into_iter()
        .filter(|(_, v)| v.title == "Task update")
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0.conversation_id, "chat-a");
    assert!(sent[0].1.body.contains("Notify after restart"));
    drop(engine);
    let channel = Arc::new(FakeChannel::default());
    let runtime_state = SqliteState::open(&path).await.unwrap();
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        runtime_state.clone(),
        vec![channel.clone()],
    )
    .with_task_board(reopened)
    .with_task_consumer("restart-test".into());
    engine.restore_bindings().await.unwrap();
    refresh_and_deliver_tasks(&engine).await.unwrap();
    assert!(!channel.sent().iter().any(|(_, v)| v.title == "Task update"));
}

#[tokio::test]
async fn task_notifications_cross_event_pages_without_skipping_the_final_event() {
    let (_dir, service, id) = task_fixture().await;
    let channel = Arc::new(FakeChannel::default());
    let runtime_state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        runtime_state.clone(),
        vec![channel.clone()],
    )
    .with_task_board(service.clone());
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let options = task_write_options(&service, &id).await;
    for index in 0..105 {
        service.store().execute(serde_json::json!({"command":"task.update","task":id,"title":format!("Revision {index}")}),options.clone()).await.unwrap();
    }
    service
        .store()
        .execute(
            serde_json::json!({"command":"task.fail","task":id,"reason":"Last event"}),
            options,
        )
        .await
        .unwrap();
    for _ in 0..4 {
        refresh_and_deliver_tasks(&engine).await.unwrap();
    }
    let sent: Vec<_> = channel
        .sent()
        .into_iter()
        .filter(|(_, v)| v.title == "Task update")
        .collect();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].1.body.contains("Last event"));
    assert_eq!(
        runtime_state
            .notification_cursor("default", 0)
            .await
            .unwrap(),
        service.store().latest_sequence().await.unwrap()
    );
}

#[tokio::test]
async fn cancel_task_reason_does_not_change_task_and_unbound_events_are_skipped() {
    let (_dir, service, id) = task_fixture().await;
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_task_board(service.clone());
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let token = task_button(&engine, &channel, &id, "Wait").await;
    engine
        .handle_inbound(InboundEnvelope::action(
            "ask-reason",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            token,
        ))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/cancel"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "Ordinary prompt, not a task reason"))
        .await
        .unwrap();
    assert_eq!(
        service.store().snapshot().await.unwrap().tasks[0].status,
        agentix_task::TaskStatus::InProgress
    );
    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    service
        .execute(
            serde_json::json!({"command":"task.wait","task":id,"reason":"No bound conversation"}),
            task_write_options(&service, &id).await,
        )
        .await
        .unwrap();
    refresh_and_deliver_tasks(&engine).await.unwrap();
    assert!(!channel.sent().iter().any(|(_, v)| v.title == "Task update"));
}

fn user_input_request(request_id: &str, questions: &serde_json::Value) -> InteractionRequest {
    InteractionRequest {
        rpc_id: serde_json::json!(request_id),
        method: "item/tool/requestUserInput".into(),
        session_id: "thr_a".into(),
        turn_id: "turn-plan".into(),
        item_id: Some("item-plan".into()),
        kind: InteractionKind::UserInput,
        title: "Codex needs input".into(),
        detail: String::new(),
        available_decisions: Vec::new(),
        payload: serde_json::json!({"questions": questions}),
        auto_resolution_ms: None,
    }
}

async fn click_action(engine: &Engine, event_id: &str, token: String) {
    engine
        .handle_inbound(InboundEnvelope::action(
            event_id,
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner-42",
            token,
        ))
        .await
        .unwrap();
}

fn multiplexer_snapshot() -> MultiplexerSnapshot {
    MultiplexerSnapshot {
        sessions: vec![MultiplexerSession {
            id: "$1".into(),
            name: "agentix".into(),
            windows: vec![MultiplexerWindow {
                id: "@1".into(),
                index: "0".into(),
                name: "codex:agentix".into(),
                panes: vec![
                    MultiplexerPane {
                        id: "%1".into(),
                        index: "0".into(),
                        active: false,
                        current_command: "codex".into(),
                        cwd: "/work/parser".into(),
                        agent_session: Some(SessionId::new("thr_a")),
                    },
                    MultiplexerPane {
                        id: "%2".into(),
                        index: "1".into(),
                        active: true,
                        current_command: "fish".into(),
                        cwd: "/work/parser".into(),
                        agent_session: None,
                    },
                    MultiplexerPane {
                        id: "%3".into(),
                        index: "2".into(),
                        active: false,
                        current_command: "cargo".into(),
                        cwd: "/work/parser".into(),
                        agent_session: None,
                    },
                ],
            }],
        }],
    }
}

#[tokio::test]
async fn telegram_session_picker_sends_one_named_card_per_session_and_attaches_its_target() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/sessions"))
        .await
        .unwrap();
    let cards = channel.sent();
    assert_eq!(cards.len(), 2);
    for (index, (name, id)) in [("Parser cleanup", "thr_a"), ("Daemon startup", "thr_b")]
        .iter()
        .enumerate()
    {
        let card = &cards[index].1;
        assert_eq!(card.title, format!("Codex · {name}"));
        assert!(card.body.contains(id));
        assert_eq!(card.actions.len(), 1);
        assert_eq!(card.actions[0].label, "Attach");
    }
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(InboundEnvelope::action_from_message(
            "pick-second",
            conversation.clone(),
            "owner",
            cards[1].1.actions[0].token.clone(),
            MessageRef::new(conversation.clone(), "m2"),
        ))
        .await
        .unwrap();
    assert!(agent.calls().contains(&"attach:thr_b".to_owned()));
    assert_eq!(
        channel.disabled_actions(),
        vec![
            MessageRef::new(conversation.clone(), "m2"),
            MessageRef::new(conversation, "m1")
        ]
    );
    assert!(channel.sent().iter().skip(2).any(|(_, view)| {
        view.title.contains("Daemon startup")
            && view
                .subtitle
                .as_deref()
                .is_some_and(|s| s.contains("Attached"))
    }));
    engine
        .handle_inbound(InboundEnvelope::text(
            "refresh-sessions",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            "/sessions",
        ))
        .await
        .unwrap();
    let cards = channel.sent();
    let current = &cards.last().unwrap().1;
    assert_eq!(current.title, "Codex · Daemon startup");
    assert!(current.body.contains("✓ Attached"));
    assert!(current.actions.is_empty());
    assert_eq!(cards[cards.len() - 2].1.actions.len(), 1);
}

#[tokio::test]
async fn telegram_session_picker_cleans_only_the_selected_list_even_if_one_edit_fails() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    for (id, chat) in [
        ("first-list", "chat-a"),
        ("other-chat", "chat-b"),
        ("second-list", "chat-a"),
    ] {
        engine
            .handle_inbound(InboundEnvelope::text(
                id,
                ConversationRef::new(ChannelKind::Telegram, chat),
                "owner",
                "/sessions",
            ))
            .await
            .unwrap();
    }
    let cards = channel.sent();
    assert_eq!(cards.len(), 6);
    *channel.fail_disable_message.lock().unwrap() = Some("m2".into());
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(InboundEnvelope::action_from_message(
            "select-old-list",
            conversation.clone(),
            "owner",
            cards[0].1.actions[0].token.clone(),
            MessageRef::new(conversation.clone(), "m1"),
        ))
        .await
        .unwrap();
    assert!(agent.calls().contains(&"attach:thr_a".to_owned()));
    assert_eq!(
        channel.disabled_actions(),
        vec![
            MessageRef::new(conversation.clone(), "m1"),
            MessageRef::new(conversation.clone(), "m2")
        ]
    );
    let stale = engine
        .handle_inbound(InboundEnvelope::action(
            "consumed-sibling",
            conversation,
            "owner",
            cards[1].1.actions[0].token.clone(),
        ))
        .await;
    assert!(matches!(stale, Err(EngineError::InvalidAction)));
}

#[tokio::test]
async fn telegram_session_picker_uses_workspace_then_id_for_unnamed_sessions() {
    for (cwd, expected) in [(Some("/work/parser/"), "parser"), (None, "thr_a")] {
        let agent = Arc::new(FakeAgent::new());
        {
            let mut sessions = agent.sessions.lock().unwrap();
            sessions.truncate(1);
            sessions[0].name = Some("  ".into());
            sessions[0].preview = Some("preview is not a session name".into());
            sessions[0].cwd = cwd.map(str::to_owned);
        }
        let channel = Arc::new(FakeChannel::default());
        let engine = Engine::new(
            agent,
            SqliteState::in_memory().await.unwrap(),
            vec![channel.clone()],
        );
        engine
            .handle_inbound(inbound("chat-a", "/sessions"))
            .await
            .unwrap();
        assert_eq!(channel.sent()[0].1.title, format!("Codex · {expected}"));
        assert!(channel.sent()[0].1.body.contains("thr_a"));
    }
}

#[tokio::test]
async fn existing_session_topic_opens_directly_from_the_picker() {
    let chat = ConversationRef::new(ChannelKind::Slack, "T:C");
    let state = SqliteState::in_memory().await.unwrap();
    state
        .save_session_topic(&chat, &SessionId::new("thr_a"), "one")
        .await
        .unwrap();
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..Default::default()
    });
    let engine = Engine::new(Arc::new(FakeAgent::new()), state, vec![channel.clone()]);
    engine
        .handle_inbound(InboundEnvelope::text(
            "list",
            chat.clone(),
            "owner",
            "/sessions",
        ))
        .await
        .unwrap();
    let sent = channel.sent();
    let picker = &sent.last().unwrap().1;
    assert_eq!(picker.actions[0].label, "Open topic");
    assert_eq!(
        serde_json::to_value(&picker.actions[0]).unwrap()["url"],
        "https://example.test/topic/one"
    );
    assert!(sent.iter().all(|(dest, _)| dest == &chat));
}

#[tokio::test]
async fn retrying_topic_creation_updates_the_original_picker_after_a_lost_edit() {
    let chat = ConversationRef::new(ChannelKind::Feishu, "oc_chat");
    let state = SqliteState::in_memory().await.unwrap();
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Feishu),
        ..Default::default()
    });
    let engine = Engine::new(Arc::new(FakeAgent::new()), state, vec![channel.clone()]);
    engine
        .handle_inbound(InboundEnvelope::text(
            "list",
            chat.clone(),
            "owner",
            "/sessions",
        ))
        .await
        .unwrap();
    let (message, picker) = channel
        .messages
        .lock()
        .unwrap()
        .iter()
        .next()
        .map(|(k, v)| (k.clone(), v.clone()))
        .unwrap();
    let create = |id, index: usize| {
        InboundEnvelope::action_from_message(
            id,
            chat.clone(),
            "owner",
            picker.actions[index].token.clone(),
            message.clone(),
        )
    };
    *channel.next_update_failures.lock().unwrap() = 1;
    assert!(engine.handle_inbound(create("first", 0)).await.is_err());
    engine.handle_inbound(create("retry", 0)).await.unwrap();
    engine.handle_inbound(create("sibling", 1)).await.unwrap();
    let messages = channel.messages.lock().unwrap();
    assert_eq!(messages.len(), 3, "one picker and two roots");
    assert!(
        messages[&message]
            .actions
            .iter()
            .all(|button| button.label == "Open topic" && button.url.is_some())
    );
}

#[tokio::test]
async fn slack_session_picker_keeps_one_message_with_section_actions() {
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..FakeChannel::default()
    });
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(InboundEnvelope::text(
            "sessions",
            ConversationRef::new(ChannelKind::Slack, "chat-a"),
            "owner",
            "/sessions",
        ))
        .await
        .unwrap();
    let sent = channel.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1.sections.len(), 2);
    assert_eq!(sent[0].1.actions.len(), 2);
    assert_eq!(sent[0].1.title, "Existing Codex sessions");
    assert_eq!(sent[0].1.actions[0].label, "Create topic");
    assert!(
        sent[0]
            .1
            .body
            .contains("**1 · Codex · thr_a · Parser cleanup**")
    );
}

#[tokio::test]
async fn session_picker_shows_agent_short_id_and_title() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel {
        channel_kind: Some(ChannelKind::Feishu),
        ..FakeChannel::default()
    });
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(InboundEnvelope::text(
            "sessions",
            ConversationRef::new(ChannelKind::Feishu, "chat-a"),
            "owner",
            "/sessions",
        ))
        .await
        .unwrap();

    let view = channel.sent().last().unwrap().1.clone();
    assert_eq!(
        view.body,
        "> **1 · Codex · thr_a · Parser cleanup**\n> 🟡 **Status:** Idle\n> 📁 **Workspace:** `/work/parser`\n\n> **2 · Codex · thr_b · Daemon startup**\n> 🟡 **Status:** Idle\n> 📁 **Workspace:** `/work/daemon`"
    );
    assert_eq!(view.sections.len(), 2);
    assert_eq!(
        view.sections[0].action_tokens,
        [view.actions[0].token.clone()]
    );
    assert_eq!(
        view.sections[1].action_tokens,
        [view.actions[1].token.clone()]
    );
    assert!(view.sections[0].body.contains("/work/parser"));
    assert!(view.sections[1].body.contains("/work/daemon"));
    assert!(view.body.contains("thr_a"));
    assert!(view.body.contains("thr_b"));
    assert_eq!(
        view.actions
            .iter()
            .map(|action| action.label.as_str())
            .collect::<Vec<_>>(),
        vec!["Attach", "Attach"]
    );
    assert!(
        view.actions
            .iter()
            .all(|action| action.style == ActionStyle::Default)
    );

    engine
        .handle_inbound(InboundEnvelope::action_from_message(
            "attach-by-title",
            ConversationRef::new(ChannelKind::Feishu, "chat-a"),
            "owner",
            view.actions[0].token.clone(),
            MessageRef::new(ConversationRef::new(ChannelKind::Feishu, "chat-a"), "m1"),
        ))
        .await
        .unwrap();
    assert!(agent.calls().contains(&"attach:thr_a".to_string()));
    assert_eq!(
        channel.disabled_actions(),
        vec![MessageRef::new(
            ConversationRef::new(ChannelKind::Feishu, "chat-a"),
            "m1"
        )]
    );
}

#[tokio::test]
async fn session_picker_disables_the_current_session_button_without_a_title_marker() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel {
        channel_kind: Some(ChannelKind::Feishu),
        ..FakeChannel::default()
    });
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(InboundEnvelope::text(
            "attach",
            ConversationRef::new(ChannelKind::Feishu, "chat-a"),
            "owner",
            "/attach thr_a",
        ))
        .await
        .unwrap();
    engine
        .handle_inbound(InboundEnvelope::text(
            "sessions",
            ConversationRef::new(ChannelKind::Feishu, "chat-a"),
            "owner",
            "/sessions",
        ))
        .await
        .unwrap();

    let view = channel.sent().last().unwrap().1.clone();
    assert!(
        !view
            .body
            .contains("**1 · Codex · thr_a · Parser cleanup** · 📎 **Attached**")
    );
    assert_eq!(view.sections.len(), 2);
    assert!(!view.sections[0].body.contains("📎 **Attached**"));
    assert_eq!(view.actions.len(), 2);
    let actions = serde_json::to_value(&view.actions).unwrap();
    assert_eq!(actions[0]["disabled"], true);
    assert_eq!(
        view.sections[0].action_tokens,
        [view.actions[0].token.clone()]
    );
    assert_eq!(
        view.sections[1].action_tokens,
        [view.actions[1].token.clone()]
    );
    assert!(view.body.contains("**2 · Codex · thr_b · Daemon startup**"));
    assert_eq!(
        view.actions
            .iter()
            .map(|action| action.label.as_str())
            .collect::<Vec<_>>(),
        vec!["Attached", "Attach"]
    );
}

#[tokio::test]
async fn multiplexer_picker_cleanup_failure_does_not_block_navigation_or_other_cards() {
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/rmux"))
        .await
        .unwrap();
    let token = channel.sent()[0].1.actions[0].token.clone();
    let footer = channel.sent()[1].1.actions[0].token.clone();
    *channel.next_update_failures.lock().unwrap() = 1;
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(InboundEnvelope::action(
            "choose-session",
            conversation.clone(),
            "owner",
            token,
        ))
        .await
        .unwrap();
    assert_eq!(channel.updated().len(), 1);
    assert_eq!(channel.updated()[0].0.message_id, "m2");
    assert!(channel.updated()[0].1.actions.is_empty());
    assert_eq!(channel.sent().last().unwrap().1.title, "rmux · agentix");
    assert!(
        engine
            .handle_inbound(InboundEnvelope::action(
                "stale-footer",
                conversation,
                "owner",
                footer
            ))
            .await
            .is_err()
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn multiplexer_pickers_show_details_and_remove_only_consumed_list_controls() {
    for kind in [
        ChannelKind::Telegram,
        ChannelKind::Feishu,
        ChannelKind::Slack,
    ] {
        let agent = Arc::new(FakeAgent::new());
        {
            let mut snapshot = agent.snapshot.lock().unwrap();
            let mut other = snapshot.sessions[0].clone();
            other.id = "$2".into();
            other.name = "other".into();
            snapshot.sessions.push(other);
        }
        let channel = Arc::new(FakeChannel {
            channel_kind: Some(kind),
            ..FakeChannel::default()
        });
        let engine = Engine::new(
            agent,
            SqliteState::in_memory().await.unwrap(),
            vec![channel.clone()],
        );
        let conversation = ConversationRef::new(kind, "chat-a");
        engine
            .handle_inbound(InboundEnvelope::text(
                "root",
                conversation.clone(),
                "owner",
                "/rmux",
            ))
            .await
            .unwrap();
        let root_end = channel.sent().len();
        let root = channel.sent();
        let first = root
            .iter()
            .flat_map(|(_, v)| &v.actions)
            .find(|a| a.label == "Select")
            .expect("Session detail must have a Select button")
            .token
            .clone();
        let sibling = root
            .iter()
            .flat_map(|(_, v)| &v.actions)
            .filter(|a| a.label == "Select")
            .nth(1)
            .unwrap()
            .token
            .clone();
        if kind == ChannelKind::Telegram {
            assert_eq!(root.len(), 3);
            assert_eq!(root[0].1.title, "agentix");
            assert!(root[0].1.body.contains("window"));
            assert_eq!(root[0].1.actions.len(), 1);
        } else {
            assert_eq!(root[0].1.sections.len(), 2);
            assert_eq!(root[0].1.sections[0].action_tokens, vec![first.clone()]);
        }
        engine
            .handle_inbound(InboundEnvelope::text(
                "independent",
                conversation.clone(),
                "owner",
                "/rmux",
            ))
            .await
            .unwrap();
        let independent_end = channel.sent().len();
        assert!(
            engine
                .handle_inbound(InboundEnvelope::action(
                    "wrong-owner",
                    conversation.clone(),
                    "stranger",
                    first.clone()
                ))
                .await
                .is_err()
        );
        assert!(
            engine
                .handle_inbound(InboundEnvelope::action(
                    "wrong-chat",
                    ConversationRef::new(kind, "chat-b"),
                    "owner",
                    first.clone()
                ))
                .await
                .is_err()
        );
        assert!(channel.updated().is_empty());
        engine
            .handle_inbound(InboundEnvelope::action_from_message(
                "choose-session",
                conversation.clone(),
                "owner",
                first,
                MessageRef::new(conversation.clone(), "m1"),
            ))
            .await
            .unwrap();
        let updates = channel.updated();
        assert_eq!(updates.len(), root_end);
        assert!(
            updates.iter().all(
                |(m, v)| m.message_id[1..].parse::<usize>().unwrap() <= root_end
                    && v.actions.is_empty()
                    && v.sections.iter().all(|s| s.action_tokens.is_empty())
            )
        );
        assert!(
            engine
                .handle_inbound(InboundEnvelope::action(
                    "stale-root",
                    conversation.clone(),
                    "owner",
                    sibling
                ))
                .await
                .is_err()
        );
        let windows = channel.sent();
        let window_token = windows[independent_end..]
            .iter()
            .flat_map(|(_, v)| &v.actions)
            .find(|a| a.label == "Select")
            .unwrap()
            .token
            .clone();
        let window_end = windows.len();
        engine
            .handle_inbound(InboundEnvelope::action(
                "choose-window",
                conversation.clone(),
                "owner",
                window_token.clone(),
            ))
            .await
            .unwrap();
        let updated_ids = channel
            .updated()
            .iter()
            .map(|(m, _)| m.message_id.clone())
            .collect::<Vec<_>>();
        for id in independent_end + root_end + 1..=window_end {
            assert!(updated_ids.contains(&format!("m{id}")));
        }
        for id in root_end + 1..=independent_end {
            assert!(!updated_ids.contains(&format!("m{id}")));
        }
        assert!(
            engine
                .handle_inbound(InboundEnvelope::action(
                    "stale-window",
                    conversation.clone(),
                    "owner",
                    window_token
                ))
                .await
                .is_err()
        );
        let pane_views = channel.sent();
        let window_cards = window_end - independent_end - root_end;
        let panes = &pane_views[window_end + window_cards..];
        let attach = panes
            .iter()
            .flat_map(|(_, v)| &v.actions)
            .find(|a| a.label == "Attach")
            .unwrap()
            .token
            .clone();
        let run = panes
            .iter()
            .flat_map(|(_, v)| &v.actions)
            .find(|a| a.label == "Run agent")
            .unwrap()
            .token
            .clone();
        if kind == ChannelKind::Telegram {
            assert_eq!(panes.len(), 4);
            assert!(panes[0].1.body.contains("/work/parser"));
            assert_eq!(panes[0].1.actions[0].label, "Attach");
            assert_eq!(panes[1].1.actions[0].label, "Run agent");
            assert!(panes[2].1.body.contains("Busy"));
            assert!(panes[2].1.actions.is_empty());
        } else {
            let view = &panes[0].1;
            assert_eq!(view.sections.len(), 3);
            assert_eq!(view.sections[0].action_tokens, vec![attach.clone()]);
            assert_eq!(view.sections[1].action_tokens, vec![run.clone()]);
            assert!(view.sections[2].action_tokens.is_empty());
        }
        let cleanup_before = channel.updated().len();
        engine
            .handle_inbound(InboundEnvelope::action(
                "choose-pane",
                conversation.clone(),
                "owner",
                run,
            ))
            .await
            .unwrap();
        let updates = channel.updated();
        assert!(
            updates[cleanup_before..]
                .iter()
                .all(|(_, v)| v.actions.is_empty()
                    && v.sections.iter().all(|s| s.action_tokens.is_empty()))
        );
        assert_eq!(
            updates.len() - cleanup_before,
            if kind == ChannelKind::Telegram { 3 } else { 1 }
        );
        assert!(
            engine
                .handle_inbound(InboundEnvelope::action(
                    "stale-pane",
                    conversation,
                    "owner",
                    attach
                ))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // Compare transport layouts and callback targets in the same scenario.
async fn multiplexer_window_picker_pairs_details_with_each_select_button() {
    for kind in [
        ChannelKind::Telegram,
        ChannelKind::Feishu,
        ChannelKind::Slack,
    ] {
        let agent = Arc::new(FakeAgent::new());
        agent.snapshot.lock().unwrap().sessions[0]
            .windows
            .push(MultiplexerWindow {
                id: "@2".into(),
                index: "1".into(),
                name: "logs".into(),
                panes: vec![MultiplexerPane {
                    id: "%4".into(),
                    index: "0".into(),
                    active: true,
                    current_command: "fish".into(),
                    cwd: "/work/logs".into(),
                    agent_session: None,
                }],
            });
        let channel = Arc::new(FakeChannel {
            channel_kind: Some(kind),
            ..FakeChannel::default()
        });
        let engine = Engine::new(
            agent,
            SqliteState::in_memory().await.unwrap(),
            vec![channel.clone()],
        );
        let conversation = ConversationRef::new(kind, "chat-a");
        engine
            .handle_inbound(InboundEnvelope::text(
                "attach",
                conversation.clone(),
                "owner",
                "/attach thr_a",
            ))
            .await
            .unwrap();
        engine
            .handle_inbound(InboundEnvelope::text(
                "root",
                conversation.clone(),
                "owner",
                "/rmux",
            ))
            .await
            .unwrap();
        let token = channel
            .sent()
            .iter()
            .rev()
            .flat_map(|(_, view)| &view.actions)
            .find(|a| a.label == "Select")
            .unwrap()
            .token
            .clone();
        let before = channel.sent().len();
        let updates_before = channel.updated().len();
        engine
            .handle_inbound(InboundEnvelope::action(
                "windows",
                conversation.clone(),
                "owner",
                token,
            ))
            .await
            .unwrap();
        let sent = channel.sent();
        let views = &sent[before + channel.updated().len() - updates_before..];
        let second_token = if kind == ChannelKind::Telegram {
            assert_eq!(
                views.len(),
                3,
                "Each window has its own card, followed by management controls"
            );
            for (view, name) in views[..2].iter().zip(["codex:agentix", "logs"]) {
                assert_eq!(view.1.title, name);
                assert_eq!(view.1.actions.len(), 1);
                assert_eq!(view.1.actions[0].label, "Select");
            }
            assert!(views[0].1.body.contains("3 panes"));
            assert!(views[0].1.body.contains("/work/parser"));
            assert!(views[0].1.body.contains("Attached"));
            assert!(views[0].1.body.contains("Idle shell"));
            assert!(views[1].1.body.contains("1 pane"));
            assert_eq!(
                views[2]
                    .1
                    .actions
                    .iter()
                    .map(|a| a.label.as_str())
                    .collect::<Vec<_>>(),
                vec!["+ Window", "← Back"]
            );
            views[1].1.actions[0].token.clone()
        } else {
            assert_eq!(views.len(), 1);
            let view = &views[0].1;
            assert_eq!(view.sections.len(), 2);
            for (index, name) in ["codex:agentix", "logs"].iter().enumerate() {
                assert_eq!(&view.sections[index].title, name);
                assert_eq!(
                    view.sections[index].action_tokens,
                    vec![view.actions[index].token.clone()]
                );
                assert_eq!(view.actions[index].label, "Select");
            }
            assert!(view.sections[0].body.contains("/work/parser"));
            assert!(view.sections[0].body.contains("Attached"));
            assert!(view.sections[1].body.contains("1 pane"));
            view.actions[1].token.clone()
        };
        engine
            .handle_inbound(InboundEnvelope::action(
                "select-second",
                conversation,
                "owner",
                second_token,
            ))
            .await
            .unwrap();
        assert_eq!(
            channel.sent().last().unwrap().1.title,
            "rmux · agentix · logs"
        );
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // Keep navigation and callback ownership assertions together.
async fn multiplexer_browser_auto_selects_one_backend_and_navigates_to_panes() {
    let agent = Arc::new(FakeAgent::new());
    agent.snapshot.lock().unwrap().sessions[0]
        .windows
        .push(MultiplexerWindow {
            id: "@2".into(),
            index: "1".into(),
            name: "logs".into(),
            panes: Vec::new(),
        });
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");

    engine
        .handle_inbound(inbound("chat-a", "/rmux"))
        .await
        .unwrap();
    let root = channel.sent().last().unwrap().1.clone();
    assert_eq!(root.title, "Terminal · rmux");
    assert!(!root.body.contains("tmux"));
    assert!(agent.calls().contains(&"mux-snapshot:auto".into()));

    let session_token = channel
        .sent()
        .iter()
        .flat_map(|(_, view)| &view.actions)
        .find(|action| action.label == "Select")
        .unwrap()
        .token
        .clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "open-mux-session",
            conversation.clone(),
            "owner",
            session_token,
        ))
        .await
        .unwrap();
    let sent = channel.sent();
    let session = &sent[sent.len() - 3].1;
    assert_eq!(session.title, "codex:agentix");
    assert!(session.body.contains("3 panes"));
    assert!(session.body.contains("/work/parser"));
    assert_eq!(session.actions.len(), 1);
    assert_eq!(session.actions[0].label, "Select");
    assert_eq!(sent[sent.len() - 2].1.title, "logs");
    let window_token = session.actions[0].token.clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "open-mux-window",
            conversation.clone(),
            "owner",
            window_token,
        ))
        .await
        .unwrap();
    let window = channel.sent().last().unwrap().1.clone();
    assert_eq!(window.title, "rmux · agentix · codex:agentix");
    let sent = channel.sent();
    let panes = &sent[sent.len() - 4..];
    assert!(panes[0].1.body.contains("**0 · codex** · Codex"));
    assert!(
        panes[1]
            .1
            .body
            .contains("**1 · fish** · Active · Idle shell")
    );
    assert!(panes[2].1.body.contains("**2 · cargo** · Busy"));
    let labels = panes
        .iter()
        .flat_map(|(_, view)| &view.actions)
        .map(|action| action.label.as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"Attach"));
    assert!(labels.contains(&"Run agent"));
    assert!(!labels.iter().any(|label| label.starts_with("2 ·")));
    assert!(labels.contains(&"Split ↔"));
    assert!(labels.contains(&"Split ↕"));
    assert!(!labels.iter().any(|label| label.contains("Shell")));

    let split_token = window
        .actions
        .iter()
        .find(|action| action.label == "Split ↔")
        .unwrap()
        .token
        .clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "split-active-mux-pane",
            conversation,
            "owner",
            split_token,
        ))
        .await
        .unwrap();
    workspace_directory_tests::click(&engine, &channel, "Create").await;
    assert!(agent.calls().iter().any(|call| {
        call.contains("SplitPane")
            && call.contains("%2")
            && call.contains("cwd: \"/work/parser\"")
            && call.contains("launch_agent: false")
    }));
}

#[tokio::test]
async fn multiplexer_creation_waits_for_agent_selection_before_attaching() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");

    engine
        .handle_inbound(inbound("chat-a", "/rmux"))
        .await
        .unwrap();
    let root = channel.sent().last().unwrap().1.clone();
    let new_session_token = root
        .actions
        .iter()
        .find(|action| action.label == "+ Session")
        .unwrap()
        .token
        .clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "new-mux-session",
            conversation,
            "owner",
            new_session_token,
        ))
        .await
        .unwrap();

    workspace_directory_tests::click(&engine, &channel, "Create").await;
    let picker = channel.sent().last().unwrap().1.clone();
    assert!(picker.body.contains("Choose the agent"));
    let token = picker
        .actions
        .iter()
        .find(|a| a.label == "Codex")
        .unwrap()
        .token
        .clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "select-codex",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            token,
        ))
        .await
        .unwrap();
    let result = channel.sent().last().unwrap().1.clone();
    assert_eq!(result.subtitle.as_deref(), Some("Attached · thr_mux_"));
    assert!(result.body.contains("Codex started"));
    assert!(agent.calls().iter().any(|call| {
        call.contains("NewSession")
            && call.contains("name: \"shell\"")
            && call.contains("cwd: \"/work/multiplexer\"")
            && call.contains("launch_agent: false")
    }));
}

#[tokio::test]
async fn multiplexer_window_creation_uses_defaults_and_waits_for_agent() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");

    engine
        .handle_inbound(inbound("chat-a", "/rmux"))
        .await
        .unwrap();
    let session_token = channel
        .sent()
        .iter()
        .rev()
        .flat_map(|(_, view)| &view.actions)
        .find(|action| action.label == "Select")
        .unwrap()
        .token
        .clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "open-mux-session",
            conversation.clone(),
            "owner",
            session_token,
        ))
        .await
        .unwrap();
    let new_window_token = channel
        .sent()
        .last()
        .unwrap()
        .1
        .actions
        .iter()
        .find(|action| action.label == "+ Window")
        .unwrap()
        .token
        .clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "new-mux-window",
            conversation,
            "owner",
            new_window_token,
        ))
        .await
        .unwrap();

    workspace_directory_tests::click(&engine, &channel, "Create").await;
    assert!(agent.calls().iter().any(|call| {
        call.contains("NewWindow")
            && call.contains("session_id: \"$1\"")
            && call.contains("name: \"shell\"")
            && call.contains("cwd: \"/work/multiplexer\"")
            && call.contains("launch_agent: false")
    }));
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .body
            .contains("Choose the agent")
    );
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .actions
            .iter()
            .any(|a| a.label == "Codex")
    );
}

#[tokio::test]
async fn session_picker_abbreviates_the_home_workspace() {
    let home = std::env::var("HOME").expect("the test user should have HOME set");
    let agent = Arc::new(FakeAgent::with_sessions(vec![SessionSummary {
        id: SessionId::new("thr_home"),
        name: Some("Agentix".into()),
        preview: None,
        cwd: Some(format!("{home}/src/agentix")),
        updated_at: Some(1),
        status: SessionStatus::Active,
        terminal: None,
    }]));
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound("chat-a", "/sessions"))
        .await
        .unwrap();

    let view = channel.sent().last().unwrap().1.clone();
    assert!(view.body.contains("📁 **Workspace:** `~/src/agentix`"));
    assert!(!view.body.contains(&home));
}

#[tokio::test]
async fn session_picker_shows_terminal_multiplexer_location() {
    let agent = Arc::new(FakeAgent::with_sessions(vec![SessionSummary {
        id: SessionId::new("thr_rmux"),
        name: Some("Agentix".into()),
        preview: None,
        cwd: Some("/work/agentix".into()),
        updated_at: Some(1),
        status: SessionStatus::Active,
        terminal: Some(TerminalLocation {
            multiplexer: agentix_domain::MultiplexerKind::default(),
            session: "agentix".into(),
            window_index: "1".into(),
            window_name: "codex:agentix".into(),
            pane_index: "0".into(),
            pane_id: "%36".into(),
        }),
    }]));
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound("chat-a", "/sessions"))
        .await
        .unwrap();

    let sent = channel.sent();
    let body = &sent.last().unwrap().1.body;
    assert!(body.contains("🖥️ **rmux** · `agentix` · `1` (`codex:agentix`) · `0`"));
    assert!(!body.contains("Terminal:"));
    assert!(!body.contains("Session:"));
    assert!(!body.contains("Window:"));
    assert!(!body.contains("Pane:"));
    assert!(!body.contains("%36"));
}

#[tokio::test]
async fn attach_hydrates_one_turn_then_starts_or_steers() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();

    let calls = agent.calls();
    assert!(calls.contains(&"attach:thr_a".to_string()));
    assert!(calls.contains(&"history:thr_a:1".to_string()));
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .body
            .contains("previous answer")
    );
    assert!(
        !channel
            .sent()
            .last()
            .unwrap()
            .1
            .body
            .contains("cargo test --workspace")
    );

    engine
        .handle_inbound(inbound("chat-a", "first prompt"))
        .await
        .unwrap();
    assert!(
        agent
            .calls()
            .contains(&"start:thr_a:first prompt".to_string())
    );

    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
        })
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "change focus"))
        .await
        .unwrap();
    assert!(
        agent
            .calls()
            .contains(&"steer:thr_a:turn_live:change focus".to_string())
    );
}

#[tokio::test]
async fn failed_inbound_events_can_be_retried_with_the_same_event_id() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel]);
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");

    engine
        .handle_inbound(InboundEnvelope::text(
            "attach-before-retry",
            conversation.clone(),
            "owner",
            "/attach thr_a",
        ))
        .await
        .unwrap();
    agent.fail_next_start();
    let retryable =
        || InboundEnvelope::text("retryable-event", conversation.clone(), "owner", "retry me");

    assert!(engine.handle_inbound(retryable()).await.is_err());
    engine.handle_inbound(retryable()).await.unwrap();

    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.as_str() == "start:thr_a:retry me")
            .count(),
        2
    );
}

#[tokio::test]
async fn binding_commit_is_not_rolled_back_by_a_menu_side_effect_failure() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    channel.fail_menu_updates();
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel]);

    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "still attached"))
        .await
        .unwrap();

    assert!(
        agent
            .calls()
            .contains(&"start:thr_a:still attached".to_string())
    );
}

#[tokio::test]
async fn attaching_the_current_session_only_sends_a_short_notice() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");

    engine
        .handle_inbound(InboundEnvelope::text(
            "attach-first",
            conversation.clone(),
            "owner",
            "/attach thr_a",
        ))
        .await
        .unwrap();
    let calls_after_first_attach = agent.calls();

    engine
        .handle_inbound(InboundEnvelope::text(
            "attach-again",
            conversation,
            "owner",
            "/attach thr_a",
        ))
        .await
        .unwrap();

    assert_eq!(agent.calls(), calls_after_first_attach);
    let sent = channel.sent();
    let notice = &sent.last().unwrap().1;
    assert_eq!(notice.body, "This session is already attached.");
    assert!(!notice.body.contains("previous answer"));
}

#[tokio::test]
async fn attach_uses_the_durable_epoch_after_restart_without_a_saved_binding() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    for index in 0..5 {
        state
            .attach(
                &conversation,
                &SessionId::new(format!("thr_previous_{index}")),
            )
            .await
            .unwrap();
        state.detach(&conversation).await.unwrap();
    }
    let engine = Engine::new(agent, state.clone(), vec![channel]);

    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();

    assert_eq!(
        state.current_session(&conversation).await.unwrap(),
        Some(SessionId::new("thr_a"))
    );
}

#[tokio::test]
async fn attached_session_commands_are_gated_and_update_the_channel_menu() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound("chat-a", "/status"))
        .await
        .unwrap();
    assert!(
        !agent
            .calls()
            .iter()
            .any(|call| call.starts_with("command:"))
    );
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .body
            .contains("Attach a session")
    );

    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    assert!(channel.session_commands().last().unwrap().1);

    engine
        .handle_inbound(inbound_as("chat-a", "owner-2", "/status"))
        .await
        .unwrap();
    assert!(agent.calls().contains(&"command:thr_a:Status".to_string()));
    assert_eq!(channel.sent().last().unwrap().1.title, "Codex command");

    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    assert!(!channel.session_commands().last().unwrap().1);
}

#[tokio::test]
async fn exit_forwards_to_agent_and_keeps_binding_until_session_exits() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/exit"))
        .await
        .unwrap();
    assert!(agent.calls().contains(&"command:thr_a:Exit".to_string()));
    assert!(!agent.calls().contains(&"detach:thr_a".to_string()));
    assert!(channel.session_commands().last().unwrap().1);
    engine
        .handle_inbound(inbound("chat-a", "/current"))
        .await
        .unwrap();
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .title
            .contains("Parser cleanup")
    );
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    assert!(!channel.session_commands().last().unwrap().1);
}

#[tokio::test]
async fn exit_rejection_keeps_the_session_attached() {
    for read_only in [false, true] {
        let mut agent = FakeAgent::new();
        agent.read_only = read_only;
        agent.uncertain_command = Some("Exit could not be confirmed".into());
        let agent = Arc::new(agent);
        let channel = Arc::new(FakeChannel::default());
        let engine = Engine::new(
            agent.clone(),
            SqliteState::in_memory().await.unwrap(),
            vec![channel.clone()],
        );
        engine
            .handle_inbound(inbound("chat-a", "/attach thr_a"))
            .await
            .unwrap();
        engine
            .handle_inbound(inbound("chat-a", "/exit"))
            .await
            .unwrap();
        assert_eq!(
            agent.calls().contains(&"command:thr_a:Exit".to_string()),
            !read_only
        );
        assert!(!agent.calls().contains(&"detach:thr_a".to_string()));
        assert!(channel.session_commands().last().unwrap().1);
    }
}

#[tokio::test]
async fn rename_without_an_argument_collects_the_next_im_message() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/rename"))
        .await
        .unwrap();
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .body
            .contains("Reply with the new session name")
    );
    engine
        .handle_inbound(inbound("chat-a", "Parser cleanup renamed"))
        .await
        .unwrap();

    assert!(
        agent
            .calls()
            .contains(&"command:thr_a:Rename(Some(\"Parser cleanup renamed\"))".to_string())
    );
    assert!(
        !agent
            .calls()
            .contains(&"command:thr_a:Rename(None)".to_string())
    );
}

#[tokio::test]
async fn help_groups_commands_by_level_in_alphabetical_order() {
    for task_board in [false, true] {
        for read_only in [false, true] {
            let (_dir, service, _) = task_fixture().await;
            let mut agent = FakeAgent::new();
            agent.read_only = read_only;
            let channel = Arc::new(FakeChannel::default());
            let mut engine = Engine::new(
                Arc::new(agent),
                SqliteState::in_memory().await.unwrap(),
                vec![channel.clone()],
            );
            if task_board {
                engine = engine.with_task_board(service);
            }
            for attached in [false, true] {
                if attached {
                    engine
                        .handle_inbound(inbound("chat-a", "/attach thr_a"))
                        .await
                        .unwrap();
                }
                engine
                    .handle_inbound(InboundEnvelope::text(
                        format!("help-{attached}"),
                        ConversationRef::new(ChannelKind::Telegram, "chat-a"),
                        "owner",
                        "/help",
                    ))
                    .await
                    .unwrap();
                let body = channel.sent().last().unwrap().1.body.clone();
                let body = body
                    .strip_prefix("**First-level commands**\n")
                    .unwrap_or_else(|| panic!("first-level heading: {body}"));
                let (primary, secondary) = if attached {
                    body.split_once("\n\n**Second-level commands**\n")
                        .expect("blank line before second-level heading")
                } else {
                    assert!(!body.contains("Second-level commands"));
                    (body, "")
                };
                let names = |section: &str| -> Vec<String> {
                    section
                        .lines()
                        .filter_map(|line| {
                            line.strip_prefix("**/")
                                .map(|usage| usage.split([' ', '*']).next().unwrap().to_owned())
                        })
                        .collect()
                };
                let primary = names(primary);
                let secondary = names(secondary);
                let mut expected_primary = vec!["attach", "cancel", "help", "rmux", "sessions"];
                if task_board {
                    expected_primary = vec![
                        "attach",
                        "cancel",
                        "dashboard",
                        "help",
                        "issue",
                        "issues",
                        "milestones",
                        "rmux",
                        "sessions",
                    ];
                }
                assert_eq!(primary, expected_primary);
                for commands in [&primary, &secondary] {
                    assert!(
                        commands.windows(2).all(|pair| pair[0] < pair[1]),
                        "commands must be sorted and unique: {commands:?}"
                    );
                }
                if attached {
                    for name in ["current", "detach", "history", "last"] {
                        assert!(secondary.iter().any(|command| command == name));
                    }
                    assert_eq!(secondary.iter().any(|name| name == "model"), !read_only);
                    for name in ["board", "jobs", "task", "tasks"] {
                        assert_eq!(secondary.iter().any(|command| command == name), task_board);
                    }
                    assert_eq!(
                        body.contains("This session is connected read-only."),
                        read_only
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn help_reflects_whether_a_session_is_attached() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound_as("chat-a", "owner-2", "/help"))
        .await
        .unwrap();
    let detached = channel.sent().last().unwrap().1.clone();
    assert!(detached.body.contains("/sessions"));
    assert!(detached.body.contains("/attach <thread-id>"));
    assert!(!detached.body.contains("/model"));

    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    let attached = channel.sent().last().unwrap().1.clone();
    assert!(attached.body.contains("/current"));
    assert!(attached.body.contains("/model [id]"));
    assert!(attached.body.contains("/mcp"));
    for view in [&detached, &attached] {
        for command in ["/help", "/cancel", "/sessions", "/rmux", "/attach"] {
            assert!(
                view.body
                    .lines()
                    .any(|line| line.starts_with(&format!("**{command}")) && line.contains("** — ")),
                "missing description for {command}: {}",
                view.body
            );
        }
        for line in view.body.lines().filter(|line| line.starts_with("**/")) {
            let (usage, description) = line
                .split_once(" — ")
                .expect("each command needs a description");
            assert!(usage.starts_with("**/") && usage.ends_with("**"));
            assert!(!description.contains("**"));
            assert!(!description.trim().is_empty());
            assert!(!line.contains(" · /"));
        }
    }
}

#[tokio::test]
async fn unsupported_command_returns_detached_help_and_is_not_retried() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound("chat-a", "/does-not-exist"))
        .await
        .unwrap();

    let invalid = channel.sent().last().unwrap().1.clone();
    assert_eq!(invalid.title, "Invalid command");
    assert_eq!(invalid.status, agentix_core::ViewStatus::Warning);
    assert!(invalid.body.contains("unknown command: /does-not-exist"));
    assert!(invalid.body.contains("/sessions"));
    assert!(invalid.body.contains("/attach <thread-id>"));
    assert!(!invalid.body.contains("/model"));
    let sent = channel.sent().len();
    engine
        .handle_inbound(inbound("chat-a", "/does-not-exist"))
        .await
        .unwrap();
    assert_eq!(channel.sent().len(), sent);
}

#[tokio::test]
async fn unsupported_command_returns_attached_help_without_switching_the_attachment() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/does-not-exist"))
        .await
        .unwrap();

    let invalid = channel.sent().last().unwrap().1.clone();
    assert_eq!(invalid.title, "Invalid command");
    assert_eq!(invalid.status, agentix_core::ViewStatus::Warning);
    assert!(invalid.body.contains("unknown command: /does-not-exist"));
    assert!(invalid.body.contains("/current"));
    assert!(invalid.body.contains("/model [id]"));
    assert!(invalid.body.contains("/mcp"));
    engine
        .handle_inbound(inbound("chat-a", "/status"))
        .await
        .unwrap();

    let calls = agent.calls();
    assert!(!calls.iter().any(|call| call.contains(":New")));
    assert!(calls.contains(&"command:thr_a:Status".to_string()));
}

#[tokio::test]
async fn model_and_reasoning_choices_can_be_selected_for_the_attached_session() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/model"))
        .await
        .unwrap();

    let model = channel.sent().last().unwrap().1.clone();
    assert_eq!(model.subtitle.as_deref(), Some("thr_a · Parser cleanup"));
    assert_eq!(
        model
            .actions
            .iter()
            .map(|action| action.label.as_str())
            .collect::<Vec<_>>(),
        ["GPT-5.6", "GPT-5.6 Terra"]
    );
    engine
        .handle_inbound(InboundEnvelope::action(
            "select-model",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner-42",
            model.actions[1].token.clone(),
        ))
        .await
        .unwrap();
    assert!(
        agent
            .calls()
            .contains(&"command:thr_a:Model(Some(\"gpt-5.6-terra\"))".to_string())
    );

    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/reasoning"))
        .await
        .unwrap();
    let reasoning = channel.sent().last().unwrap().1.clone();
    assert_eq!(
        reasoning
            .actions
            .iter()
            .map(|action| action.label.as_str())
            .collect::<Vec<_>>(),
        ["Medium", "High"]
    );
    engine
        .handle_inbound(InboundEnvelope::action(
            "select-reasoning",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner-42",
            reasoning.actions[1].token.clone(),
        ))
        .await
        .unwrap();
    assert!(
        agent
            .calls()
            .contains(&"command:thr_a:Reasoning(Some(\"high\"))".to_string())
    );
}

#[tokio::test]
async fn fork_binding_storage_failure_does_not_repeat_remote_creation() {
    let agent = Arc::new(FakeAgent::new());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(
        agent.clone(),
        state.clone(),
        vec![Arc::new(FakeChannel::default())],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    state.reject_binding_writes(true).await;
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    let input = || InboundEnvelope::text("fork-storage", conversation.clone(), "owner", "/fork");
    let error = engine.handle_inbound(input()).await.unwrap_err();
    state.reject_binding_writes(false).await;
    engine.handle_inbound(input()).await.unwrap();
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.ends_with(":Fork"))
            .count(),
        1
    );
    assert_eq!(state.uncertain_event_count().await.unwrap(), 1);
    assert!(error.to_string().contains("thr_fork"), "{error}");
    assert_eq!(
        state.current_session(&conversation).await.unwrap(),
        Some(SessionId::new("thr_a"))
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_fork"))
        .await
        .unwrap();
    assert_eq!(
        state.current_session(&conversation).await.unwrap(),
        Some(SessionId::new("thr_fork"))
    );
}

#[tokio::test]
async fn fork_binding_survives_old_stop_button_update_failure() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "working"))
        .await
        .unwrap();
    let stop = channel
        .sent()
        .iter()
        .flat_map(|(_, view)| &view.actions)
        .find(|action| action.label == "Stop")
        .unwrap()
        .token
        .clone();
    *channel.next_update_failures.lock().unwrap() = 1;
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    let input = || InboundEnvelope::text("fork-once", conversation.clone(), "owner", "/fork");
    let first = engine.handle_inbound(input()).await;
    engine.handle_inbound(input()).await.unwrap();
    assert_eq!(*channel.next_update_failures.lock().unwrap(), 0);
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.ends_with(":Fork"))
            .count(),
        1
    );
    assert!(first.is_ok());
    assert_eq!(
        state.current_session(&conversation).await.unwrap(),
        Some(SessionId::new("thr_fork"))
    );
    let _ = engine
        .handle_inbound(InboundEnvelope::action(
            "old-stop",
            conversation,
            "owner",
            stop,
        ))
        .await;
    assert!(!agent.calls().iter().any(|call| call.starts_with("stop:")));
}

#[tokio::test]
async fn command_notice_failure_does_not_replay_the_command_or_drop_inline_prompt() {
    for text in ["/review", "/plan investigate"] {
        let agent = Arc::new(FakeAgent::new());
        let channel = Arc::new(FakeChannel::default());
        let engine = Engine::new(
            agent.clone(),
            SqliteState::in_memory().await.unwrap(),
            vec![channel.clone()],
        );
        engine
            .handle_inbound(inbound("chat-a", "/attach thr_a"))
            .await
            .unwrap();
        *channel.command_send_failures.lock().unwrap() = 1;
        let input = || {
            InboundEnvelope::text(
                "command-notice",
                ConversationRef::new(ChannelKind::Telegram, "chat-a"),
                "owner",
                text,
            )
        };
        let _ = engine.handle_inbound(input()).await;
        engine.handle_inbound(input()).await.unwrap();
        assert_eq!(*channel.command_send_failures.lock().unwrap(), 0);
        assert_eq!(
            agent
                .calls()
                .iter()
                .filter(|call| call.starts_with("command:"))
                .count(),
            1,
            "{text}"
        );
        if text.starts_with("/plan") {
            assert_eq!(
                agent
                    .calls()
                    .iter()
                    .filter(|call| call.as_str() == "start:thr_a:investigate")
                    .count(),
                1
            );
        }
    }
}

#[tokio::test]
async fn command_error_notice_failure_preserves_uncertain_outcome() {
    let mut agent = FakeAgent::new();
    agent.uncertain_command = Some("response lost".into());
    let agent = Arc::new(agent);
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    *channel.command_send_failures.lock().unwrap() = 1;
    let input = || {
        InboundEnvelope::text(
            "uncertain-command",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            "/review",
        )
    };
    assert!(engine.handle_inbound(input()).await.is_err());
    engine.handle_inbound(input()).await.unwrap();
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.starts_with("command:"))
            .count(),
        1
    );
    assert_eq!(state.uncertain_event_count().await.unwrap(), 1);
}

#[tokio::test]
async fn uncertain_backend_outcome_does_not_replay_the_input() {
    let state = SqliteState::in_memory().await.unwrap();
    let mut agent = FakeAgent::new();
    agent.uncertain_start = Some("response lost".into());
    let agent = Arc::new(agent);
    let engine = Engine::new(
        agent.clone(),
        state.clone(),
        vec![Arc::new(FakeChannel::default())],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let input = || {
        InboundEnvelope::text(
            "uncertain-input",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            "execute once",
        )
    };
    assert!(engine.handle_inbound(input()).await.is_err());
    let _ = engine.handle_inbound(input()).await;
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.as_str() == "start:thr_a:execute once")
            .count(),
        1
    );
    assert_eq!(state.uncertain_event_count().await.unwrap(), 1);
}

#[tokio::test]
async fn owner_persistence_failure_releases_unexecuted_input_for_retry() {
    let state = SqliteState::in_memory().await.unwrap();
    let agent = Arc::new(FakeAgent::new());
    let engine = Engine::new(
        agent.clone(),
        state.clone(),
        vec![Arc::new(FakeChannel::default())],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    state.reject_owner_writes(true).await;
    let input = || {
        InboundEnvelope::text(
            "owner-failure",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            "retry after storage failure",
        )
    };
    let error = engine.handle_inbound(input()).await.unwrap_err();
    assert!(error.to_string().contains("injected owner failure"));
    assert!(!agent.calls().iter().any(|call| call.starts_with("start:")));
    state.reject_owner_writes(false).await;
    engine.handle_inbound(input()).await.unwrap();
    engine.handle_inbound(input()).await.unwrap();
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.as_str() == "start:thr_a:retry after storage failure")
            .count(),
        1,
        "an input rejected before execution must remain retryable"
    );
}

#[tokio::test]
async fn completion_notice_failure_does_not_keep_the_finished_turn_active() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "first prompt"))
        .await
        .unwrap();
    let active = engine.working_turns().await;
    assert_eq!(active.len(), 1);
    *channel.next_update_failures.lock().unwrap() = 1;
    assert!(
        engine
            .handle_agent_event(AgentEvent::TurnCompleted {
                session_id: "thr_a".into(),
                turn_id: active[0].1.clone(),
                status: TurnStatus::Completed,
                error: None,
            })
            .await
            .is_ok()
    );
    assert_eq!(*channel.next_update_failures.lock().unwrap(), 0);
    engine
        .handle_inbound(inbound("chat-a", "next prompt"))
        .await
        .unwrap();
    assert!(
        agent
            .calls()
            .contains(&"start:thr_a:next prompt".to_owned()),
        "the next prompt must start a new turn after remote completion"
    );
    assert!(!agent.calls().iter().any(|call| call.starts_with("steer:")));
}

#[tokio::test]
async fn queue_notice_failure_does_not_replay_accepted_prompt_after_restart() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("state.db");
    let state = SqliteState::open(&path).await.unwrap();
    let agent = Arc::new(FakeAgent::with_queue_support());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
        })
        .await
        .unwrap();
    *channel.queue_send_failures.lock().unwrap() = 1;
    let event = || {
        InboundEnvelope::text(
            "queued-event",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            "follow-up",
        )
    };
    let result = engine.handle_inbound(event()).await;
    assert_eq!(*channel.queue_send_failures.lock().unwrap(), 0);
    engine.handle_inbound(event()).await.unwrap();
    assert_eq!(
        agent.queued_prompts.lock().unwrap().len(),
        1,
        "notification failure must not make the accepted input retryable"
    );
    assert!(result.is_ok(), "an accepted prompt remains successful");
    drop(engine);
    let restarted = Engine::new(
        agent.clone(),
        SqliteState::open(&path).await.unwrap(),
        vec![channel],
    );
    restarted.restore_bindings().await.unwrap();
    restarted.handle_inbound(event()).await.unwrap();
    assert_eq!(agent.queued_prompts.lock().unwrap().len(), 1);
    assert!(!agent.calls().iter().any(|call| call.starts_with("start:")));
}

#[tokio::test]
async fn running_codex_turn_queues_follow_ups_and_exposes_them_in_im() {
    let agent = Arc::new(FakeAgent::with_queue_support());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
        })
        .await
        .unwrap();

    engine
        .handle_inbound(inbound("chat-a", "first follow-up"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "second follow-up"))
        .await
        .unwrap();

    let calls = agent.calls();
    assert!(calls.contains(&"queue:thr_a:first follow-up".to_string()));
    assert!(calls.contains(&"queue:thr_a:second follow-up".to_string()));
    assert!(!calls.iter().any(|call| call.starts_with("steer:")));
    let confirmation = channel.sent().last().unwrap().1.clone();
    assert_eq!(confirmation.title, "Codex · Queued");
    assert_eq!(confirmation.subtitle.as_deref(), Some("Position #2"));
    assert!(confirmation.body.contains("> second follow-up"));

    engine
        .handle_inbound(inbound("chat-a", "/queue"))
        .await
        .unwrap();

    let queue = channel.sent().last().unwrap().1.clone();
    assert_eq!(queue.title, "Codex · thr_a · Parser cleanup");
    assert_eq!(queue.subtitle.as_deref(), Some("Queue · 2 messages"));
    assert!(queue.body.contains("> **1**\n> first follow-up"));
    assert!(queue.body.contains("> **2**\n> second follow-up"));
}

#[tokio::test]
async fn attach_hydrates_the_latest_running_turn_with_a_stop_action() {
    let agent = Arc::new(FakeAgent::with_history(vec![TurnSummary {
        id: "turn_running".into(),
        status: TurnStatus::InProgress,
        user_text: Some("keep working".into()),
        agent_text: Some("still running".into()),
        tools: Vec::new(),
        items: Vec::new(),
    }]));
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();

    let running = channel.sent().last().unwrap().1.clone();
    assert_eq!(running.actions.len(), 1);
    assert_eq!(running.actions[0].label, "Stop");

    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "new direction"))
        .await
        .unwrap();
    assert!(
        agent
            .calls()
            .contains(&"steer:thr_a:turn_running:new direction".to_string())
    );

    engine
        .handle_inbound(InboundEnvelope::action(
            "stop-hydrated-turn",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner-42",
            running.actions[0].token.clone(),
        ))
        .await
        .unwrap();
    assert!(
        agent
            .calls()
            .contains(&"stop:thr_a:turn_running".to_string())
    );

    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_running".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    assert_eq!(channel.updated().len(), 1);
}

fn visible_stop_messages(channel: &FakeChannel) -> Vec<MessageRef> {
    channel
        .messages
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, view)| view.actions.iter().any(|action| action.label == "Stop"))
        .map(|(message, _)| message.clone())
        .collect()
}

#[tokio::test]
async fn attach_stop_button_moves_to_only_the_latest_attached_running_turn() {
    for kind in [
        ChannelKind::Telegram,
        ChannelKind::Feishu,
        ChannelKind::Slack,
    ] {
        let agent = Arc::new(FakeAgent::with_history(vec![TurnSummary {
            id: "turn_running".into(),
            status: TurnStatus::InProgress,
            user_text: Some("keep working".into()),
            agent_text: Some("still running".into()),
            tools: Vec::new(),
            items: Vec::new(),
        }]));
        let channel = Arc::new(FakeChannel {
            channel_kind: Some(kind),
            reject_unchanged_updates: true,
            streaming_interval: Some(std::time::Duration::ZERO),
            ..FakeChannel::default()
        });
        let engine = Engine::new(
            agent.clone(),
            SqliteState::in_memory().await.unwrap(),
            vec![channel.clone()],
        );
        let chat = ConversationRef::new(kind, "chat-a");
        let other_chat = ConversationRef::new(kind, "chat-b");
        let commands = [
            (&chat, "/attach thr_a", true),
            (&chat, "/history", true),
            (&chat, "/attach thr_b", true),
            (&chat, "/attach thr_a", true),
            (&other_chat, "/attach thr_a", true),
            (&other_chat, "/detach", false),
            (&chat, "/attach thr_a", true),
            (&chat, "/attach thr_b", false),
        ];
        for (index, (conversation, command, running)) in commands.into_iter().enumerate() {
            if index == 7 {
                agent.history_turns.lock().unwrap()[0].status = TurnStatus::Completed;
            }
            let old_token = visible_stop_messages(&channel).first().map(|message| {
                (
                    message.conversation.clone(),
                    channel.messages.lock().unwrap()[message].actions[0]
                        .token
                        .clone(),
                )
            });
            engine
                .handle_inbound(InboundEnvelope::text(
                    format!("command-{index}"),
                    conversation.clone(),
                    "owner",
                    command,
                ))
                .await
                .unwrap();
            let visible = visible_stop_messages(&channel);
            assert_eq!(visible.len(), usize::from(running), "{kind:?}: {command}");
            if running {
                assert_eq!(&visible[0].conversation, conversation);
            }
            if command != "/history"
                && let Some((old_conversation, token)) = old_token
            {
                let result = engine
                    .handle_inbound(InboundEnvelope::action(
                        format!("stale-stop-{index}"),
                        old_conversation,
                        "owner",
                        token,
                    ))
                    .await;
                assert!(matches!(result, Err(EngineError::InvalidAction)));
            }
        }
        engine
            .handle_agent_event(AgentEvent::AgentMessageDelta {
                session_id: "thr_b".into(),
                turn_id: "turn_running".into(),
                item_id: "late-item".into(),
                delta: "late output".into(),
            })
            .await
            .unwrap();
        assert!(visible_stop_messages(&channel).is_empty());
        assert!(!agent.calls().iter().any(|call| call.starts_with("stop:")));
    }
}

#[tokio::test]
async fn attach_stop_button_does_not_return_on_superseded_turn_updates() {
    let agent = Arc::new(FakeAgent::with_history(vec![TurnSummary {
        id: "turn_old".into(),
        status: TurnStatus::InProgress,
        user_text: Some("old prompt".into()),
        agent_text: Some("old response".into()),
        tools: Vec::new(),
        items: Vec::new(),
    }]));
    let channel = Arc::new(FakeChannel {
        streaming_interval: Some(std::time::Duration::ZERO),
        ..FakeChannel::default()
    });
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
        })
        .await
        .unwrap();
    assert!(visible_stop_messages(&channel).is_empty());
    for turn in ["turn_new", "turn_old"] {
        engine
            .handle_agent_event(AgentEvent::AgentMessageDelta {
                session_id: "thr_a".into(),
                turn_id: turn.into(),
                item_id: format!("item-{turn}"),
                delta: "more output".into(),
            })
            .await
            .unwrap();
        assert_eq!(visible_stop_messages(&channel).len(), 1);
    }
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_old".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "follow up"))
        .await
        .unwrap();
    assert!(
        agent
            .calls()
            .contains(&"steer:thr_a:turn_new:follow up".into())
    );
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    assert!(visible_stop_messages(&channel).is_empty());
}

#[tokio::test]
async fn late_output_cannot_restore_stop_on_an_old_turn_after_the_latest_turn_finishes() {
    let channel = Arc::new(FakeChannel {
        streaming_interval: Some(std::time::Duration::ZERO),
        ..FakeChannel::default()
    });
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "start work"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_latest".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_latest".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            item_id: "late-item".into(),
            delta: "late output".into(),
        })
        .await
        .unwrap();
    assert!(visible_stop_messages(&channel).is_empty());
}

#[tokio::test]
async fn attach_and_history_render_one_message_per_turn_with_distinct_speakers() {
    let agent = Arc::new(FakeAgent::with_history(vec![
        TurnSummary {
            id: "turn_first_long_identifier".into(),
            status: TurnStatus::Completed,
            user_text: Some("first question\nwith context".into()),
            agent_text: Some("First **answer**".into()),
            tools: Vec::new(),
            items: Vec::new(),
        },
        TurnSummary {
            id: "turn_second_long_identifier".into(),
            status: TurnStatus::InProgress,
            user_text: Some("second question".into()),
            agent_text: Some("Second answer".into()),
            tools: Vec::new(),
            items: Vec::new(),
        },
    ]));
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();

    let attached = channel.sent();
    assert_eq!(agent.history_cursors(), vec![None]);
    assert!(agent.calls().contains(&"history:thr_a:1".to_string()));
    assert_eq!(attached.len(), 2);
    assert_eq!(attached[0].1.subtitle.as_deref(), Some("Attached"));
    assert_eq!(attached[1].1.title, "Codex · thr_a · Parser cleanup");
    assert_eq!(
        attached[1].1.subtitle.as_deref(),
        Some("Turn turn_sec · Working 0s")
    );
    assert_eq!(attached[1].1.actions.len(), 1);
    assert_eq!(attached[1].1.actions[0].label, "Stop");

    engine
        .handle_inbound(inbound("chat-a", "/history"))
        .await
        .unwrap();

    let sent = channel.sent();
    let history = &sent[2..];
    assert_eq!(history.len(), 3);
    assert_eq!(history[0].1.subtitle.as_deref(), Some("History"));
    assert!(history[1].1.body.contains("first question"));
    assert_eq!(history[2].1.body, attached[1].1.body);
    assert!(history[2].1.actions.is_empty());
}

#[tokio::test]
async fn current_detach_and_lifecycle_messages_show_the_session_title_and_id() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/current"))
        .await
        .unwrap();
    assert_eq!(
        channel.sent().last().unwrap().1.title,
        "Codex · thr_a · Parser cleanup"
    );

    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .body
            .contains("thr_a · Parser cleanup")
    );
}

#[tokio::test]
async fn tool_events_do_not_render_or_appear_in_live_turns() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let before = channel.sent().len();

    engine
        .handle_agent_event(AgentEvent::ItemStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            item_id: "tool_a".into(),
            kind: "commandExecution".into(),
            label: "cargo test --workspace".into(),
        })
        .await
        .unwrap();
    assert_eq!(channel.sent().len(), before);

    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            item_id: "message_a".into(),
            delta: "Tests passed.".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::ItemCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            item: ItemSummary {
                id: "tool_a".into(),
                kind: "commandExecution".into(),
                text: Some("verbose command output".into()),
                status: Some("completed".into()),
            },
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();

    let sent = channel.sent();
    assert!(sent.last().unwrap().1.body.contains("Tests passed."));
    assert!(sent[before..].iter().all(|(_, view)| {
        !view.body.contains("cargo test --workspace")
            && !view.body.contains("verbose command output")
            && !view.body.contains("Tools")
    }));
}

#[tokio::test]
async fn live_turns_visually_separate_user_input_from_agent_output() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();

    engine
        .handle_agent_event(AgentEvent::ItemCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_live_long_identifier".into(),
            item: ItemSummary {
                id: "user_a".into(),
                kind: "userMessage".into(),
                text: Some("resume\nwith context".into()),
                status: Some("completed".into()),
            },
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_live_long_identifier".into(),
            item_id: "agent_a".into(),
            delta: "Agent **answer**".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_live_long_identifier".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();

    let view = channel.sent().last().unwrap().1.clone();
    assert_eq!(
        view.subtitle.as_deref(),
        Some("Turn turn_liv · Completed in 0s")
    );
    assert_eq!(
        view.body,
        "**👤 You**\n\n> resume\n> with context\n\n**🤖 Codex**\n\n> Agent **answer**"
    );
    assert!(!view.body.contains("You: "));
    assert!(
        !view
            .subtitle
            .as_deref()
            .unwrap()
            .contains("long_identifier")
    );
}

#[tokio::test]
async fn simultaneous_session_streams_route_by_thread_id() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-b", "/attach thr_b"))
        .await
        .unwrap();
    let before = channel.sent().len();

    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_b".into(),
            turn_id: "turn_b".into(),
            item_id: "item_b".into(),
            delta: "only for B".into(),
        })
        .await
        .unwrap();

    let sent = channel.sent();
    assert_eq!(sent.len(), before + 1);
    assert_eq!(sent.last().unwrap().0.conversation_id, "chat-b");
    assert!(sent.last().unwrap().1.title.contains("thr_b"));
    assert!(sent.last().unwrap().1.body.contains("only for B"));
}

#[tokio::test]
async fn live_turn_has_owner_bound_stop_action() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            item_id: "item_a".into(),
            delta: "working".into(),
        })
        .await
        .unwrap();

    let action = channel.sent().last().unwrap().1.actions[0].clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "callback-1",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner-42",
            action.token,
        ))
        .await
        .unwrap();

    assert!(agent.calls().contains(&"stop:thr_a:turn_live".to_string()));
}

#[tokio::test]
async fn interaction_action_is_bound_to_the_conversation_owner() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(InteractionRequest {
            rpc_id: serde_json::json!("rpc-1"),
            method: "item/commandExecution/requestApproval".into(),
            session_id: "thr_a".into(),
            turn_id: "turn-1".into(),
            item_id: Some("item-1".into()),
            kind: InteractionKind::CommandApproval,
            title: "Run command?".into(),
            detail: "cargo test".into(),
            available_decisions: vec!["accept".into(), "decline".into()],
            payload: serde_json::json!({}),
            auto_resolution_ms: None,
        }))
        .await
        .unwrap();

    let actions = channel.sent().last().unwrap().1.actions.clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "callback-2",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner-42",
            actions[0].token.clone(),
        ))
        .await
        .unwrap();
    let resolved = channel.updated().last().unwrap().1.clone();
    assert!(resolved.actions.is_empty());
    assert_eq!(resolved.status, agentix_core::ViewStatus::Success);
    assert!(resolved.body.contains("**Selected:** Allow once"));
    let sibling_error = engine
        .handle_inbound(InboundEnvelope::action(
            "callback-3",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner-42",
            actions[1].token.clone(),
        ))
        .await
        .unwrap_err();
    assert!(matches!(sibling_error, EngineError::InvalidAction));
}

#[tokio::test]
async fn external_approval_resolution_clears_buttons_without_inventing_a_decision() {
    for (kind, label) in [
        (ChannelKind::Telegram, "Telegram"),
        (ChannelKind::Feishu, "Feishu"),
        (ChannelKind::Slack, "Slack"),
    ] {
        let agent = Arc::new(FakeAgent::new());
        let channel = Arc::new(FakeChannel {
            channel_kind: Some(kind),
            ..FakeChannel::default()
        });
        let state = SqliteState::in_memory().await.unwrap();
        let engine = Engine::new(agent, state, vec![channel.clone()]);

        engine
            .handle_inbound(InboundEnvelope::text(
                "attach",
                ConversationRef::new(kind, "chat-a"),
                "owner-42",
                "/attach thr_a",
            ))
            .await
            .unwrap();
        engine
            .handle_agent_event(AgentEvent::InteractionRequested(InteractionRequest {
                rpc_id: serde_json::json!(91),
                method: "item/commandExecution/requestApproval".into(),
                session_id: "thr_a".into(),
                turn_id: "turn-1".into(),
                item_id: Some("item-1".into()),
                kind: InteractionKind::CommandApproval,
                title: "Command approval".into(),
                detail: "cargo test".into(),
                available_decisions: vec!["accept".into(), "decline".into()],
                payload: serde_json::json!({}),
                auto_resolution_ms: None,
            }))
            .await
            .unwrap();
        let old_token = channel.sent().last().unwrap().1.actions[0].token.clone();

        engine
            .handle_agent_event(AgentEvent::InteractionResolved {
                session_id: "thr_a".into(),
                request_id: "91".into(),
            })
            .await
            .unwrap();

        let resolved = channel.updated().last().unwrap().1.clone();
        assert!(resolved.actions.is_empty());
        assert_eq!(resolved.status, agentix_core::ViewStatus::Muted);
        assert!(
            resolved
                .body
                .contains(&format!("**Resolved:** Outside {label}"))
        );
        let error = engine
            .handle_inbound(InboundEnvelope::action(
                "stale-approval",
                ConversationRef::new(kind, "chat-a"),
                "owner-42",
                old_token,
            ))
            .await
            .unwrap_err();
        assert!(matches!(error, EngineError::InvalidAction));
    }
}

#[tokio::test]
async fn plan_questions_are_answered_one_at_a_time_with_buttons_and_other_text() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(user_input_request(
            "input-1",
            &serde_json::json!([
                {
                    "id": "approach",
                    "header": "Approach",
                    "question": "Which implementation approach?",
                    "options": [
                        {"label": "Fast", "description": "Make the smallest change."},
                        {"label": "Thorough", "description": "Cover every edge case."}
                    ]
                },
                {
                    "id": "details",
                    "header": "Details",
                    "question": "How should rollout work?",
                    "options": [
                        {"label": "Immediate", "description": "Enable it now."},
                        {"label": "Staged", "description": "Enable it gradually."}
                    ]
                }
            ]),
        )))
        .await
        .unwrap();

    let first = channel.sent().last().unwrap().1.clone();
    assert!(first.body.contains("**Question 1 of 2 · Approach**"));
    assert!(first.body.contains("Which implementation approach?"));
    assert_eq!(
        first
            .actions
            .iter()
            .map(|action| action.label.as_str())
            .collect::<Vec<_>>(),
        vec!["Fast", "Thorough", "Other…"]
    );
    let fast = first.actions[0].token.clone();
    click_action(&engine, "choose-fast", fast).await;

    let second = channel.updated().last().unwrap().1.clone();
    assert!(second.body.contains("1. **Approach:** Fast"));
    assert!(second.body.contains("**Question 2 of 2 · Details**"));
    let other = second
        .actions
        .iter()
        .find(|action| action.label == "Other…")
        .unwrap()
        .token
        .clone();
    click_action(&engine, "choose-other", other).await;
    let awaiting_text = channel.updated().last().unwrap().1.clone();
    assert!(awaiting_text.actions.is_empty());
    assert!(awaiting_text.body.contains("Reply with your custom answer"));

    engine
        .handle_inbound(inbound_as(
            "chat-a",
            "owner-42",
            "Use a staged rollout with a feature flag",
        ))
        .await
        .unwrap();

    let decisions = agent.interaction_decisions();
    assert_eq!(decisions.len(), 1);
    assert_eq!(
        decisions[0].response,
        serde_json::json!({
            "answers": {
                "approach": {"answers": ["Fast"]},
                "details": {"answers": ["Use a staged rollout with a feature flag"]}
            }
        })
    );
    let completed = channel.updated().last().unwrap().1.clone();
    assert!(completed.actions.is_empty());
    assert_eq!(completed.status, agentix_core::ViewStatus::Success);
    assert!(
        completed
            .body
            .contains("2. **Details:** Use a staged rollout with a feature flag")
    );
}

#[tokio::test]
async fn cancel_leaves_custom_plan_input_and_restores_its_choices() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(user_input_request(
            "input-cancel",
            &serde_json::json!([{
                "id": "approach",
                "header": "Approach",
                "question": "Which approach?",
                "options": [{"label": "Fast", "description": "Small change."}]
            }]),
        )))
        .await
        .unwrap();
    let other = channel
        .sent()
        .last()
        .unwrap()
        .1
        .actions
        .iter()
        .find(|action| action.label == "Other…")
        .unwrap()
        .token
        .clone();
    click_action(&engine, "choose-other-before-cancel", other).await;

    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/cancel"))
        .await
        .unwrap();

    assert!(agent.interaction_decisions().is_empty());
    let restored = channel.updated().last().unwrap().1.clone();
    assert!(restored.actions.iter().any(|action| action.label == "Fast"));
    assert!(
        restored
            .actions
            .iter()
            .any(|action| action.label == "Other…")
    );
    assert_eq!(
        channel.sent().last().unwrap().1.body,
        "Pending reply cancelled."
    );
}

#[tokio::test]
async fn external_plan_resolution_clears_buttons_and_pending_text_reply() {
    for (kind, label) in [
        (ChannelKind::Telegram, "Telegram"),
        (ChannelKind::Feishu, "Feishu"),
        (ChannelKind::Slack, "Slack"),
    ] {
        let agent = Arc::new(FakeAgent::new());
        let channel = Arc::new(FakeChannel {
            channel_kind: Some(kind),
            ..FakeChannel::default()
        });
        let state = SqliteState::in_memory().await.unwrap();
        let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

        engine
            .handle_inbound(InboundEnvelope::text(
                "attach",
                ConversationRef::new(kind, "chat-a"),
                "owner-42",
                "/attach thr_a",
            ))
            .await
            .unwrap();
        engine
            .handle_agent_event(AgentEvent::InteractionRequested(user_input_request(
                "input-external",
                &serde_json::json!([{
                    "id": "approach",
                    "header": "Approach",
                    "question": "Which approach?",
                    "options": [{"label": "Fast", "description": "Small change."}]
                }]),
            )))
            .await
            .unwrap();
        let initial = channel.sent().last().unwrap().1.clone();
        let other = initial
            .actions
            .iter()
            .find(|action| action.label == "Other…")
            .unwrap()
            .token
            .clone();
        engine
            .handle_inbound(InboundEnvelope::action(
                "choose-other",
                ConversationRef::new(kind, "chat-a"),
                "owner-42",
                other,
            ))
            .await
            .unwrap();

        engine
            .handle_agent_event(AgentEvent::InteractionResolved {
                session_id: "thr_a".into(),
                request_id: "input-external".into(),
            })
            .await
            .unwrap();
        let resolved = channel.updated().last().unwrap().1.clone();
        assert!(resolved.actions.is_empty());
        assert_eq!(resolved.status, agentix_core::ViewStatus::Muted);
        assert!(
            resolved
                .body
                .contains(&format!("**Resolved:** Outside {label}"))
        );

        engine
            .handle_inbound(InboundEnvelope::text(
                "prompt",
                ConversationRef::new(kind, "chat-a"),
                "owner-42",
                "ordinary prompt",
            ))
            .await
            .unwrap();
        assert!(
            agent
                .calls()
                .contains(&"start:thr_a:ordinary prompt".to_owned())
        );
        assert!(agent.interaction_decisions().is_empty());
    }
}

#[tokio::test]
async fn restore_preserves_offline_bindings_and_turns_until_reconnect() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel {
        legacy_direct_chats: HashSet::from([ConversationRef::new(ChannelKind::Telegram, "chat-a")]),
        ..Default::default()
    });
    let state = SqliteState::in_memory().await.unwrap();
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            item_id: "item".into(),
            delta: "saved response".into(),
        })
        .await
        .unwrap();
    drop(engine);

    agent
        .unavailable_attachments
        .lock()
        .unwrap()
        .push(SessionId::new("thr_a"));
    let restarted = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    assert_eq!(restarted.restore_bindings().await.unwrap(), 1);
    assert_eq!(
        state.current_session(&conversation).await.unwrap(),
        Some(SessionId::new("thr_a"))
    );
    assert!(
        channel
            .sent()
            .iter()
            .any(|(_, view)| view.subtitle.as_deref() == Some("Online · Waiting for agent"))
    );
    assert!(!agent.calls().iter().any(|call| call.starts_with("start:")));

    agent.unavailable_attachments.lock().unwrap().clear();
    *agent.history_turns.lock().unwrap() = vec![TurnSummary {
        id: "turn_live".into(),
        status: TurnStatus::Completed,
        user_text: None,
        agent_text: Some("finished while disconnected".into()),
        tools: Vec::new(),
        items: Vec::new(),
    }];
    restarted
        .handle_agent_event(AgentEvent::SessionResumed {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    assert!(
        channel
            .updated()
            .last()
            .unwrap()
            .1
            .body
            .contains("finished while disconnected")
    );
    restarted
        .handle_inbound(inbound("chat-a", "continue"))
        .await
        .unwrap();
    assert!(agent.calls().contains(&"start:thr_a:continue".to_string()));
}

#[tokio::test]
async fn restore_reopens_persisted_agent_subscriptions() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel {
        legacy_direct_chats: HashSet::from([ConversationRef::new(ChannelKind::Telegram, "chat-a")]),
        ..Default::default()
    });
    let state = SqliteState::in_memory().await.unwrap();
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    state
        .attach(&conversation, &SessionId::new("thr_a"))
        .await
        .unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);

    assert_eq!(engine.restore_bindings().await.unwrap(), 1);
    assert!(agent.calls().contains(&"attach:thr_a".to_string()));
    assert!(channel.session_commands().last().unwrap().1);
    let online = channel.sent().last().unwrap().1.clone();
    assert_eq!(online.title, "Agentix serve");
    assert_eq!(online.subtitle.as_deref(), Some("Online · Reattached"));
    assert!(online.body.contains("Codex session thr_a · Parser cleanup"));
    engine
        .handle_inbound(inbound("chat-a", "continue"))
        .await
        .unwrap();
    assert!(agent.calls().contains(&"start:thr_a:continue".to_string()));
}

#[tokio::test]
async fn attachment_silently_syncs_commands_and_preserves_help() {
    for kind in [
        ChannelKind::Feishu,
        ChannelKind::Slack,
        ChannelKind::Telegram,
    ] {
        let agent = Arc::new(FakeAgent::new());
        let channel = Arc::new(FakeChannel {
            channel_kind: Some(kind),
            ..FakeChannel::default()
        });
        let state = SqliteState::in_memory().await.unwrap();
        let conversation = ConversationRef::new(kind, "chat-a");
        let engine = Engine::new(agent, state.clone(), vec![channel.clone()]);

        engine
            .handle_inbound(InboundEnvelope::text(
                "attach",
                conversation.clone(),
                "owner",
                "/attach thr_a",
            ))
            .await
            .unwrap();

        assert_eq!(
            state.current_session(&conversation).await.unwrap(),
            Some(SessionId::new("thr_a"))
        );
        if kind == ChannelKind::Telegram {
            assert!(channel.session_commands().last().unwrap().1);
        } else {
            assert!(
                channel.menus.lock().unwrap().is_empty(),
                "attachment requested a command card for {kind:?}"
            );
        }
        assert!(
            channel
                .synced_menus
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .commands
                .iter()
                .any(|command| command.contextual)
        );
        engine
            .handle_inbound(InboundEnvelope::text(
                "help",
                conversation,
                "owner",
                "/help",
            ))
            .await
            .unwrap();
        assert_eq!(channel.sent().last().unwrap().1.title, "Agentix commands");
    }
}

#[tokio::test]
async fn startup_skips_command_cards_and_preserves_explicit_help() {
    for kind in [ChannelKind::Feishu, ChannelKind::Slack] {
        for (session, subtitle) in [
            ("thr_a", "Online · Reattached"),
            ("thr_offline", "Online · Waiting for agent"),
            ("thr_missing", "Online · Detached"),
        ] {
            let agent = Arc::new(FakeAgent::rejecting_attachment("thr_missing"));
            agent
                .unavailable_attachments
                .lock()
                .unwrap()
                .push(SessionId::new("thr_offline"));
            let channel = Arc::new(FakeChannel {
                channel_kind: Some(kind),
                legacy_direct_chats: HashSet::from([ConversationRef::new(kind, "chat-a")]),
                ..FakeChannel::default()
            });
            let state = SqliteState::in_memory().await.unwrap();
            let conversation = ConversationRef::new(kind, "chat-a");
            state
                .attach(&conversation, &SessionId::new(session))
                .await
                .unwrap();
            let engine = Engine::new(agent, state, vec![channel.clone()]);

            engine.restore_bindings().await.unwrap();

            assert!(
                channel.session_commands().is_empty(),
                "startup requested a command card for {kind:?} / {session}"
            );
            assert_eq!(channel.synced_menus.lock().unwrap().len(), 1);
            let sent = channel.sent();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].1.title, "Agentix serve");
            assert_eq!(sent[0].1.subtitle.as_deref(), Some(subtitle));
            engine
                .handle_inbound(InboundEnvelope::text(
                    "help",
                    conversation,
                    "owner",
                    "/help",
                ))
                .await
                .unwrap();
            assert_eq!(channel.sent().last().unwrap().1.title, "Agentix commands");
        }
    }
}

#[tokio::test]
async fn restart_silently_syncs_menus_without_posting_command_cards() {
    for kind in [
        ChannelKind::Feishu,
        ChannelKind::Slack,
        ChannelKind::Telegram,
    ] {
        let agent = Arc::new(FakeAgent::new());
        let channel = Arc::new(FakeChannel {
            channel_kind: Some(kind),
            legacy_direct_chats: HashSet::from([ConversationRef::new(kind, "chat-a")]),
            ..FakeChannel::default()
        });
        let state = SqliteState::in_memory().await.unwrap();
        let conversation = ConversationRef::new(kind, "chat-a");
        state
            .attach(&conversation, &SessionId::new("thr_a"))
            .await
            .unwrap();
        let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
        engine.restore_bindings().await.unwrap();

        for notification in engine.prepare_shutdown_notifications().await.unwrap() {
            engine
                .send_shutdown_notification(notification)
                .await
                .unwrap();
        }
        if kind != ChannelKind::Telegram {
            assert!(
                channel.menus.lock().unwrap().is_empty(),
                "shutdown requested a command card for {kind:?}"
            );
        }
        assert_eq!(
            state.current_session(&conversation).await.unwrap(),
            Some(SessionId::new("thr_a"))
        );

        let restarted = Engine::new(agent, state, vec![channel.clone()]);
        restarted.restore_bindings().await.unwrap();
        if kind != ChannelKind::Telegram {
            assert!(channel.menus.lock().unwrap().is_empty());
        }
        let contextual: Vec<_> = channel
            .synced_menus
            .lock()
            .unwrap()
            .iter()
            .map(|menu| menu.commands.iter().any(|command| command.contextual))
            .collect();
        assert_eq!(contextual, vec![true, false, true]);
        let sent = channel.sent();
        assert_eq!(sent.len(), 3);
        assert!(sent.iter().all(|(_, view)| view.title == "Agentix serve"));
        assert_eq!(sent[0].1.subtitle.as_deref(), Some("Online · Reattached"));
        assert_eq!(sent[1].1.subtitle.as_deref(), Some("Offline · Detached"));
        assert_eq!(sent[2].1.subtitle.as_deref(), Some("Online · Reattached"));
    }
}

#[tokio::test]
async fn deferred_startup_notifications_skip_changed_bindings() {
    for stale_session in ["thr_a", "thr_missing"] {
        let agent = Arc::new(FakeAgent::rejecting_attachment("thr_missing"));
        let channel = Arc::new(FakeChannel::default());
        let state = SqliteState::in_memory().await.unwrap();
        let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
        state
            .attach(&conversation, &SessionId::new(stale_session))
            .await
            .unwrap();
        let engine = Engine::new(agent, state, vec![channel.clone()]);
        let updates = engine.restore_bindings_deferred().await.unwrap();
        assert!(channel.sent().is_empty());
        assert!(channel.session_commands().is_empty());
        // Even reattaching the same session invalidates the old startup notice.
        if stale_session == "thr_a" {
            engine
                .handle_inbound(inbound("chat-a", "/detach"))
                .await
                .unwrap();
        }
        engine
            .handle_inbound(inbound("chat-a", "/attach thr_a"))
            .await
            .unwrap();
        let sent = channel.sent().len();
        let menus = channel.session_commands().len();
        engine.notify_restored_bindings(updates).await.unwrap();
        assert_eq!(channel.sent().len(), sent, "sent a stale startup notice");
        assert_eq!(
            channel.session_commands().len(),
            menus,
            "replaced a newer menu"
        );
    }
}

#[tokio::test]
async fn deferred_startup_notice_rechecks_binding_after_slow_menu() {
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    state
        .attach(
            &ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            &SessionId::new("thr_a"),
        )
        .await
        .unwrap();
    let engine = Arc::new(Engine::new(
        Arc::new(FakeAgent::new()),
        state,
        vec![channel.clone()],
    ));
    let updates = engine.restore_bindings_deferred().await.unwrap();
    let entered = tokio_util::sync::CancellationToken::new();
    let release = tokio_util::sync::CancellationToken::new();
    *channel.next_menu_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    let notifications = tokio::spawn({
        let engine = engine.clone();
        async move { engine.notify_restored_bindings(updates).await }
    });
    entered.cancelled().await;
    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    release.cancel();
    notifications.await.unwrap().unwrap();
    assert!(!channel.session_commands().last().unwrap().1);
    assert!(
        !channel
            .sent()
            .iter()
            .any(|(_, view)| view.title == "Agentix serve")
    );
}

#[tokio::test]
async fn deferred_startup_turn_updates_skip_detached_sessions() {
    let state = SqliteState::in_memory().await.unwrap();
    seed_feishu_turn(&state).await;
    let channel = Arc::new(FakeChannel {
        channel_kind: Some(ChannelKind::Feishu),
        ..FakeChannel::default()
    });
    let engine = Engine::new(Arc::new(FakeAgent::new()), state, vec![channel.clone()]);
    let updates = engine.restore_bindings_deferred().await.unwrap();
    assert!(channel.updated().is_empty());
    assert!(channel.sent().is_empty());
    engine
        .handle_inbound(InboundEnvelope::text(
            "detach",
            ConversationRef::new(ChannelKind::Feishu, "saved-chat"),
            "owner-42",
            "/detach",
        ))
        .await
        .unwrap();
    let rendered_count = channel.updated().len();
    engine.notify_restored_bindings(updates).await.unwrap();
    assert_eq!(
        channel.updated().len(),
        rendered_count,
        "repainted a detached turn"
    );
}

async fn seed_feishu_turn(state: &SqliteState) {
    let channel = Arc::new(FakeChannel {
        channel_kind: Some(ChannelKind::Feishu),
        ..FakeChannel::default()
    });
    let engine = Engine::new(Arc::new(FakeAgent::new()), state.clone(), vec![channel]);
    engine
        .handle_inbound(InboundEnvelope::text(
            "feishu-attach",
            ConversationRef::new(ChannelKind::Feishu, "saved-chat"),
            "owner-42",
            "/attach thr_b",
        ))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_b".into(),
            turn_id: "feishu-turn".into(),
            item_id: "item".into(),
            delta: "Saved Feishu response".into(),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn restore_preserves_disabled_channels_without_subscribing_or_rendering_them() {
    let state = SqliteState::in_memory().await.unwrap();
    seed_feishu_turn(&state).await;
    let telegram = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    state
        .attach(&telegram, &SessionId::new("thr_a"))
        .await
        .unwrap();
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);

    assert_eq!(engine.restore_bindings().await.unwrap(), 1);
    assert!(agent.calls().contains(&"attach:thr_a".into()));
    assert!(!agent.calls().contains(&"attach:thr_b".into()));
    assert!(
        channel
            .sent()
            .iter()
            .all(|(conversation, _)| conversation == &telegram)
    );
    assert_eq!(state.list_bindings().await.unwrap().len(), 2);

    let feishu = Arc::new(FakeChannel {
        channel_kind: Some(ChannelKind::Feishu),
        ..FakeChannel::default()
    });
    let restarted = Engine::new(agent, state, vec![feishu.clone()]);
    assert_eq!(restarted.restore_bindings().await.unwrap(), 1);
    assert_eq!(feishu.updated().len(), 1);
    assert!(feishu.updated()[0].1.body.contains("Saved Feishu response"));
}

#[tokio::test]
async fn resumed_sessions_do_not_reactivate_disabled_channels() {
    let state = SqliteState::in_memory().await.unwrap();
    seed_feishu_turn(&state).await;
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        state,
        vec![Arc::new(FakeChannel::default())],
    );
    engine
        .handle_agent_event(AgentEvent::SessionResumed {
            session_id: "thr_b".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_b".into(),
            turn_id: "feishu-turn".into(),
            item_id: "item".into(),
            delta: "Later Feishu response".into(),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn shutdown_skips_disabled_channels_and_preserves_their_state() {
    let state = SqliteState::in_memory().await.unwrap();
    seed_feishu_turn(&state).await;
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        state.clone(),
        vec![channel.clone()],
    );

    assert!(
        engine
            .prepare_shutdown_notifications()
            .await
            .unwrap()
            .is_empty()
    );
    assert!(channel.sent().is_empty());
    assert!(channel.updated().is_empty());
    assert_eq!(state.list_bindings().await.unwrap().len(), 1);
}

#[tokio::test]
async fn graceful_shutdown_persists_the_binding_and_detaches_the_im() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel {
        legacy_direct_chats: HashSet::from([ConversationRef::new(ChannelKind::Telegram, "chat-a")]),
        ..Default::default()
    });
    let state = SqliteState::in_memory().await.unwrap();
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            item_id: "item_a".into(),
            delta: "still working".into(),
        })
        .await
        .unwrap();
    assert_eq!(channel.sent().last().unwrap().1.actions.len(), 1);

    let mut notifications = engine.prepare_shutdown_notifications().await.unwrap();
    assert_eq!(notifications.len(), 1);
    engine
        .send_shutdown_notification(notifications.pop().unwrap())
        .await
        .unwrap();
    assert_eq!(
        state.current_session(&conversation).await.unwrap(),
        Some(SessionId::new("thr_a"))
    );
    assert_eq!(
        channel.session_commands().last(),
        Some(&(conversation.clone(), false))
    );
    let offline = channel.sent().last().unwrap().1.clone();
    assert_eq!(offline.title, "Agentix serve");
    assert_eq!(offline.subtitle.as_deref(), Some("Offline · Detached"));
    assert!(
        offline
            .body
            .contains("Codex session thr_a · Parser cleanup")
    );
    assert!(offline.body.contains("Saved"));
    let detached_turn = channel.updated().last().unwrap().1.clone();
    assert_eq!(
        detached_turn.subtitle.as_deref(),
        Some("Turn turn_liv · In progress")
    );
    assert!(detached_turn.actions.is_empty());
    assert!(!agent.calls().contains(&"unsubscribe:thr_a".to_string()));
}

#[tokio::test]
async fn restore_discards_an_attachment_when_its_session_is_no_longer_running() {
    let agent = Arc::new(FakeAgent::rejecting_attachment("thr_missing"));
    let channel = Arc::new(FakeChannel {
        legacy_direct_chats: HashSet::from([ConversationRef::new(ChannelKind::Telegram, "chat-a")]),
        ..Default::default()
    });
    let state = SqliteState::in_memory().await.unwrap();
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    state
        .attach(&conversation, &SessionId::new("thr_missing"))
        .await
        .unwrap();
    let engine = Engine::new(agent, state.clone(), vec![channel.clone()]);

    assert_eq!(engine.restore_bindings().await.unwrap(), 0);
    assert_eq!(state.current_session(&conversation).await.unwrap(), None);
    assert_eq!(
        channel.session_commands().last(),
        Some(&(conversation, false))
    );
    let online = channel.sent().last().unwrap().1.clone();
    assert_eq!(online.title, "Agentix serve");
    assert_eq!(online.subtitle.as_deref(), Some("Online · Detached"));
    assert!(online.body.contains("thr_miss"));
    assert!(online.body.contains("no longer running"));
}

#[tokio::test]
async fn restart_reuses_the_running_turn_message_and_replaces_its_stop_action() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let directory = tempdir().unwrap();
    let state_path = directory.path().join("state.sqlite3");
    let state = SqliteState::open(&state_path).await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            item_id: "item_a".into(),
            delta: "working before restart".into(),
        })
        .await
        .unwrap();
    let running_message_id = format!("m{}", channel.sent().len());
    let old_stop_token = channel.sent().last().unwrap().1.actions[0].token.clone();
    drop(engine);

    let state = SqliteState::open(&state_path).await.unwrap();
    let restarted = Engine::new(agent.clone(), state, vec![channel.clone()]);
    assert_eq!(restarted.restore_bindings().await.unwrap(), 1);
    let restored = channel.updated();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].0.message_id, running_message_id);
    assert_eq!(restored[0].1.actions.len(), 1);
    assert_ne!(restored[0].1.actions[0].token, old_stop_token);

    restarted
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    let completed = channel.updated();
    assert_eq!(completed.len(), 2);
    assert_eq!(completed[1].0.message_id, running_message_id);
    assert!(completed[1].1.body.contains("working before restart"));
    assert!(completed[1].1.actions.is_empty());

    drop(restarted);
    let state = SqliteState::open(&state_path).await.unwrap();
    let after_completion = Engine::new(agent, state, vec![channel.clone()]);
    assert_eq!(after_completion.restore_bindings().await.unwrap(), 1);
    assert_eq!(channel.updated().len(), 2);
}

#[tokio::test]
async fn stream_updates_are_throttled_but_completion_flushes_latest_text() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let before = channel.sent().len();
    let cards_before = channel.messages.lock().unwrap().len();

    for delta in ["first", " second"] {
        engine
            .handle_agent_event(AgentEvent::AgentMessageDelta {
                session_id: "thr_a".into(),
                turn_id: "turn_live".into(),
                item_id: "item_a".into(),
                delta: delta.into(),
            })
            .await
            .unwrap();
    }
    assert_eq!(channel.sent().len(), before + 1);
    let running_message = channel
        .messages
        .lock()
        .unwrap()
        .keys()
        .find(|message| message.message_id == format!("m{}", before + 1))
        .unwrap()
        .clone();

    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    let sent = channel.sent();
    assert_eq!(sent.len(), before + 2);
    assert_eq!(channel.messages.lock().unwrap().len(), cards_before + 1);
    assert_eq!(channel.updated().last().unwrap().0, running_message);
    assert!(sent.last().unwrap().1.body.contains("first second"));
    assert!(sent.last().unwrap().1.actions.is_empty());
}

#[tokio::test]
async fn running_turn_elapsed_time_refreshes_without_replacing_stop_action() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();

    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "run the tests"))
        .await
        .unwrap();
    let started = channel.sent().last().unwrap().1.clone();
    assert_eq!(
        started.subtitle.as_deref(),
        Some("Turn turn_new · Working 0s")
    );
    assert_eq!(started.actions.len(), 1);
    let stop_token = started.actions[0].token.clone();
    let updates = channel.updated().len();
    assert_eq!(engine.refresh_working_turns().await, 0);
    assert_eq!(channel.updated().len(), updates);

    tokio::time::sleep(std::time::Duration::from_millis(1_050)).await;
    assert_eq!(engine.refresh_working_turns().await, 1);
    let refreshed = channel.sent().last().unwrap().1.clone();
    let refreshed_subtitle = refreshed.subtitle.as_deref().unwrap();
    assert!(refreshed_subtitle.starts_with("Turn turn_new · Working "));
    assert_ne!(refreshed_subtitle, "Turn turn_new · Working 0s");
    assert_eq!(refreshed.actions[0].token, stop_token);

    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    let completed = channel.sent().last().unwrap().1.clone();
    assert!(
        completed
            .subtitle
            .as_deref()
            .unwrap()
            .starts_with("Turn turn_new · Completed in ")
    );
    assert!(completed.actions.is_empty());

    let updates = channel.updated().len();
    assert_eq!(engine.refresh_working_turns().await, 0);
    assert_eq!(channel.updated().len(), updates);
}

#[tokio::test]
async fn disconnect_invalidates_buttons_from_the_old_agent_connection() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            item_id: "item_a".into(),
            delta: "working".into(),
        })
        .await
        .unwrap();
    let token = channel.sent().last().unwrap().1.actions[0].token.clone();
    engine
        .handle_agent_event(AgentEvent::Disconnected {
            generation: 1,
            reason: "socket lost".into(),
        })
        .await
        .unwrap();

    let error = engine
        .handle_inbound(InboundEnvelope::action(
            "callback-after-reconnect",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner-42",
            token,
        ))
        .await
        .unwrap_err();
    assert!(matches!(error, EngineError::InvalidAction));
}

#[tokio::test]
async fn exited_current_session_notifies_the_im_and_detaches() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let persisted = state.clone();
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    let engine = Engine::new(agent, state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            item_id: "item_a".into(),
            delta: "working".into(),
        })
        .await
        .unwrap();
    let stop_token = channel.sent().last().unwrap().1.actions[0].token.clone();
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(InteractionRequest {
            rpc_id: serde_json::json!(91),
            method: "item/commandExecution/requestApproval".into(),
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            item_id: Some("item_b".into()),
            kind: InteractionKind::CommandApproval,
            title: "Command approval".into(),
            detail: "cargo test".into(),
            available_decisions: vec!["accept".into(), "decline".into()],
            payload: serde_json::json!({}),
            auto_resolution_ms: None,
        }))
        .await
        .unwrap();
    let approval_token = channel.sent().last().unwrap().1.actions[0].token.clone();

    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();

    let interrupted = channel.updated().last().unwrap().1.clone();
    assert_eq!(interrupted.status, agentix_core::ViewStatus::Warning);
    assert!(
        interrupted
            .subtitle
            .as_deref()
            .unwrap()
            .contains("Interrupted")
    );
    assert!(interrupted.actions.is_empty());
    let notice = channel
        .sent()
        .into_iter()
        .find(|(_, view)| view.title == "Codex session exited")
        .unwrap()
        .1;
    assert_eq!(notice.title, "Codex session exited");
    assert_eq!(notice.subtitle.as_deref(), Some("Automatically detached"));
    assert!(notice.body.contains("thr_a · Parser cleanup"));
    assert_eq!(notice.status, agentix_core::ViewStatus::Warning);
    assert!(!channel.session_commands().last().unwrap().1);
    assert_eq!(
        persisted.current_session(&conversation).await.unwrap(),
        Some(SessionId::new("thr_a"))
    );

    let current_error = engine
        .handle_inbound(inbound("chat-a", "/current"))
        .await
        .unwrap_err();
    assert!(matches!(current_error, EngineError::NoCurrentSession));
    let action_error = engine
        .handle_inbound(InboundEnvelope::action(
            "callback-after-session-exit",
            conversation,
            "owner-42",
            stop_token,
        ))
        .await
        .unwrap_err();
    assert!(matches!(action_error, EngineError::InvalidAction));
    let approval_error = engine
        .handle_inbound(InboundEnvelope::action(
            "approval-after-session-exit",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner-42",
            approval_token,
        ))
        .await
        .unwrap_err();
    assert!(matches!(approval_error, EngineError::InvalidAction));
}

#[tokio::test]
async fn exited_session_preserves_finished_turn_status_and_content() {
    for status in [
        TurnStatus::Completed,
        TurnStatus::Failed,
        TurnStatus::Interrupted,
    ] {
        let agent = Arc::new(FakeAgent::with_history(vec![last_turn_fixture(
            TurnStatus::InProgress,
        )]));
        let channel = Arc::new(FakeChannel::default());
        let state = SqliteState::in_memory().await.unwrap();
        let engine = Engine::new(agent, state.clone(), vec![channel.clone()]).with_output(
            agentix_core::OutputConfig {
                show_reasoning: true,
                show_tool_calls: true,
            },
        );
        engine
            .handle_inbound(inbound("chat-a", "/attach thr_a"))
            .await
            .unwrap();
        engine
            .handle_agent_event(AgentEvent::TurnCompleted {
                session_id: "thr_a".into(),
                turn_id: "turn_last".into(),
                status,
                error: None,
            })
            .await
            .unwrap();
        let (message, finished) = channel.updated().last().unwrap().clone();
        engine
            .handle_agent_event(AgentEvent::SessionExited {
                session_id: "thr_a".into(),
            })
            .await
            .unwrap();
        let latest = channel
            .updated()
            .into_iter()
            .rev()
            .find(|(target, _)| target == &message)
            .unwrap()
            .1;
        assert_eq!(latest.subtitle, finished.subtitle);
        assert_eq!(latest.status, finished.status);
        assert_eq!(latest.body, finished.body);
        assert_eq!(latest.sections, finished.sections);
        assert!(latest.actions.is_empty());
        assert!(
            channel
                .sent()
                .iter()
                .any(|(_, view)| view.title == "Codex session exited")
        );
    }
}

#[tokio::test]
async fn exited_session_preserves_completion_after_final_edit_failure() {
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::with_history(vec![last_turn_fixture(
            TurnStatus::InProgress,
        )])),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    *channel.next_update_failures.lock().unwrap() = 1;
    assert!(
        engine
            .handle_agent_event(AgentEvent::TurnCompleted {
                session_id: "thr_a".into(),
                turn_id: "turn_last".into(),
                status: TurnStatus::Completed,
                error: None,
            })
            .await
            .is_ok()
    );
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    let view = channel.updated().last().unwrap().1.clone();
    assert!(view.subtitle.as_deref().unwrap().contains("Completed"));
    assert_eq!(view.status, agentix_core::ViewStatus::Success);
    assert!(view.actions.is_empty());
}

#[tokio::test]
async fn resumed_codex_session_reattaches_the_previous_im_conversation() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();

    engine
        .handle_agent_event(AgentEvent::SessionResumed {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();

    assert_eq!(
        state.current_session(&conversation).await.unwrap(),
        Some(SessionId::new("thr_a"))
    );
    assert_eq!(
        channel.session_commands().last(),
        Some(&(conversation.clone(), true))
    );
    let notice = channel.sent().last().unwrap().1.clone();
    assert_eq!(notice.title, "Codex session resumed");
    assert_eq!(notice.subtitle.as_deref(), Some("Automatically reattached"));
    assert!(notice.body.contains("thr_a · Parser cleanup"));
    assert_eq!(notice.status, agentix_core::ViewStatus::Success);

    engine
        .handle_inbound(inbound("chat-a", "/current"))
        .await
        .unwrap();
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .title
            .contains("Parser cleanup")
    );
}

#[tokio::test]
async fn resume_feedback_does_not_wait_for_optional_title() {
    let mut agent = FakeAgent::new();
    agent.stalled_operation = Some("list");
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(agent),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_millis(100),
        engine.handle_agent_event(AgentEvent::SessionResumed {
            session_id: "thr_a".into(),
        }),
    )
    .await
    .expect("resume feedback must not wait for title metadata")
    .unwrap();
    assert!(
        channel
            .sent()
            .iter()
            .any(|(_, view)| view.title == "Codex session resumed")
    );
}

#[tokio::test]
async fn attaching_another_session_cancels_the_suspended_session_resume() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();

    engine
        .handle_inbound(inbound("chat-a", "/attach thr_b"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionResumed {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();

    assert!(agent.calls().contains(&"unsubscribe:thr_a".to_owned()));
    assert_eq!(
        state.current_session(&conversation).await.unwrap(),
        Some(SessionId::new("thr_b"))
    );
    engine
        .handle_inbound(inbound("chat-a", "/current"))
        .await
        .unwrap();
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .title
            .contains("Daemon startup")
    );
}

#[tokio::test]
async fn history_older_uses_the_cursor_from_the_previous_page() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/history older"))
        .await
        .unwrap();

    assert_eq!(agent.history_cursors(), vec![None, Some("older".into())]);
}

#[tokio::test]
async fn history_newer_uses_the_cursor_from_the_previous_page() {
    let agent = Arc::new(FakeAgent::with_history_cursors(
        Some("older"),
        Some("newer"),
    ));
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/history newer"))
        .await
        .unwrap();

    assert_eq!(agent.history_cursors(), vec![None, Some("newer".into())]);
}

#[tokio::test]
async fn completion_invalidates_the_previous_stop_button() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            item_id: "item_a".into(),
            delta: "done soon".into(),
        })
        .await
        .unwrap();
    let token = channel.sent().last().unwrap().1.actions[0].token.clone();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();

    let error = engine
        .handle_inbound(InboundEnvelope::action(
            "late-stop",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner-42",
            token,
        ))
        .await
        .unwrap_err();
    assert!(matches!(error, EngineError::InvalidAction));
}

async fn settle_background(engine: &Engine) {
    tokio::time::timeout(std::time::Duration::from_secs(12), async {
        loop {
            let stats = engine.background_completion_statistics();
            if stats.active + stats.queued == 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("optional completions must finish within their deadline");
}

#[tokio::test]
async fn unattached_turn_completion_notifies_the_im_and_can_attach_the_session() {
    let agent = Arc::new(FakeAgent::with_history(vec![
        TurnSummary {
            id: "turn_background".into(),
            status: TurnStatus::Completed,
            user_text: Some("finish the background task".into()),
            agent_text: Some("Completed **the task**.\n\nAll checks passed.".into()),
            tools: Vec::new(),
            items: Vec::new(),
        },
        TurnSummary {
            id: "turn_newer".into(),
            status: TurnStatus::InProgress,
            user_text: Some("newer unrelated question".into()),
            agent_text: Some("newer unrelated answer".into()),
            tools: Vec::new(),
            items: Vec::new(),
        },
    ]));
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/help"))
        .await
        .unwrap();
    let before = channel.sent().len();

    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_b".into(),
            turn_id: "turn_background".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    settle_background(&engine).await;

    let sent = channel.sent();
    assert_eq!(sent.len(), before + 1);
    let notification = &sent.last().unwrap().1;
    assert_eq!(notification.title, "Codex · thr_b · Daemon startup");
    assert_eq!(
        notification.subtitle.as_deref(),
        Some("Background turn turn_bac · Completed")
    );
    assert!(notification.body.contains("> finish the background task"));
    assert!(notification.body.contains("> Completed **the task**."));
    assert!(notification.body.contains("> All checks passed."));
    assert!(!notification.body.contains("newer unrelated"));
    assert_eq!(
        serde_json::to_value(notification.status).unwrap(),
        "background"
    );
    assert!(notification.body.contains("not attached"));
    assert_eq!(notification.actions.len(), 1);
    assert_eq!(notification.actions[0].label, "Attach");
    assert_eq!(notification.actions[0].style, ActionStyle::Primary);

    click_action(
        &engine,
        "attach-background",
        notification.actions[0].token.clone(),
    )
    .await;
    assert!(agent.calls().contains(&"attach:thr_b".to_owned()));
}

#[tokio::test]
async fn background_completion_recovers_from_transient_history_failure() {
    let agent = Arc::new(FakeAgent::new());
    *agent.history_failures.lock().unwrap() = 1;
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_b".into(),
            turn_id: "turn_history".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    settle_background(&engine).await;
    let messages = channel.messages.lock().unwrap();
    let notice = messages
        .values()
        .find(|view| view.status == agentix_core::ViewStatus::Background)
        .unwrap();
    assert!(
        !notice.body.contains("Turn content is unavailable."),
        "{}",
        notice.body
    );
    assert!(notice.body.contains("previous answer"));
    assert_eq!(agent.history_cursors().len(), 2);
    assert_eq!(notice.actions[0].label, "Attach");
}

#[tokio::test]
async fn background_completion_stops_retrying_persistent_history_errors() {
    let agent = Arc::new(FakeAgent::new());
    *agent.history_failures.lock().unwrap() = 3;
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    let completion = AgentEvent::TurnCompleted {
        session_id: "thr_b".into(),
        turn_id: "turn_history".into(),
        status: TurnStatus::Completed,
        error: None,
    };
    engine.handle_agent_event(completion.clone()).await.unwrap();
    settle_background(&engine).await;
    let before = channel.sent().len();
    engine.handle_agent_event(completion).await.unwrap();
    settle_background(&engine).await;
    assert_eq!(channel.sent().len(), before);
    assert_eq!(agent.history_cursors().len(), 2);
    let messages = channel.messages.lock().unwrap();
    let notice = messages
        .values()
        .find(|view| view.status == agentix_core::ViewStatus::Background)
        .unwrap();
    assert!(notice.body.contains("Turn content is unavailable."));
    assert_eq!(notice.actions[0].label, "Attach");
}

#[tokio::test]
async fn background_completion_updates_only_its_loading_card_after_switch() {
    let mut adapter = FakeAgent::new();
    let release = Arc::new(tokio::sync::Notify::new());
    adapter.history_gate = Some(release.clone());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(adapter),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/help"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_b".into(),
            turn_id: "turn_history".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if channel
                .sent()
                .iter()
                .any(|(_, view)| view.body.contains("Loading turn content"))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let loading = channel
        .messages
        .lock()
        .unwrap()
        .iter()
        .find(|(_, view)| view.body.contains("Loading turn content"))
        .unwrap()
        .0
        .clone();
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if channel
                .updated()
                .iter()
                .any(|(id, view)| id == &loading && view.body.contains("previous answer"))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(channel.updated().iter().all(|(id, _)| id == &loading));
    let final_view = channel
        .messages
        .lock()
        .unwrap()
        .get(&loading)
        .unwrap()
        .clone();
    release.notify_one();
    click_action(
        &engine,
        "attach-completed-loading",
        final_view.actions[0].token.clone(),
    )
    .await;
}

#[tokio::test]
async fn disabling_background_notifications_cancels_in_flight_notice() {
    let mut adapter = FakeAgent::new();
    let release = Arc::new(tokio::sync::Notify::new());
    adapter.history_gate = Some(release.clone());
    let agent = Arc::new(adapter);
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_b".into(),
            turn_id: "turn_history".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    let mut next =
        Engine::new(agent, state, vec![channel.clone()]).with_background_turn_notifications(false);
    next.inherit_runtime(&engine);
    let before = channel.sent().len();
    release.notify_one();
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert_eq!(
        channel.sent().len(),
        before,
        "disabled snapshot must fence pending notices"
    );
}

#[tokio::test]
async fn background_completion_releases_event_lane_before_history_returns() {
    let mut agent = FakeAgent::new();
    agent.history_gate = Some(Arc::new(tokio::sync::Notify::new()));
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(agent),
        SqliteState::in_memory().await.unwrap(),
        vec![channel],
    );
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_millis(100),
        engine.handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_b".into(),
            turn_id: "turn_history".into(),
            status: TurnStatus::Completed,
            error: None,
        }),
    )
    .await
    .expect("history must not occupy the event lane")
    .unwrap();
}

#[tokio::test]
async fn background_completion_bounds_stalled_history_reads() {
    let mut agent = FakeAgent::new();
    agent.history_gate = Some(Arc::new(tokio::sync::Notify::new()));
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(agent),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(12),
        engine.handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_b".into(),
            turn_id: "turn_history".into(),
            status: TurnStatus::Completed,
            error: None,
        }),
    )
    .await
    .expect("background content lookup must be bounded")
    .unwrap();
    settle_background(&engine).await;
    assert!(
        channel
            .updated()
            .last()
            .unwrap()
            .1
            .body
            .contains("Turn content is unavailable.")
    );
}

#[tokio::test]
async fn disabling_background_notifications_keeps_attached_turns_visible() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_background_turn_notifications(false);
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/help"))
        .await
        .unwrap();
    let before = channel.sent().len();
    for status in [
        TurnStatus::Completed,
        TurnStatus::Failed,
        TurnStatus::Interrupted,
    ] {
        engine
            .handle_agent_event(AgentEvent::TurnCompleted {
                session_id: "thr_b".into(),
                turn_id: "turn_background".into(),
                status,
                error: None,
            })
            .await
            .unwrap();
    }
    assert_eq!(channel.sent().len(), before);
    assert!(
        agent.history_cursors().is_empty(),
        "disabled notices must not fetch content"
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_attached".into(),
            item_id: "item_answer".into(),
            delta: "Attached answer".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_attached".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    let updated = channel.updated();
    assert!(updated.last().unwrap().1.body.contains("Attached answer"));
    assert_eq!(
        updated.last().unwrap().1.status,
        agentix_core::ViewStatus::Success
    );
}

#[tokio::test]
async fn unattached_turn_completion_is_not_notified_twice() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/help"))
        .await
        .unwrap();
    let before = channel.sent().len();
    let completed = AgentEvent::TurnCompleted {
        session_id: "thr_b".into(),
        turn_id: "turn_background".into(),
        status: TurnStatus::Completed,
        error: None,
    };

    engine.handle_agent_event(completed.clone()).await.unwrap();
    settle_background(&engine).await;
    engine.handle_agent_event(completed).await.unwrap();
    settle_background(&engine).await;

    assert_eq!(channel.sent().len(), before + 1);
}

#[tokio::test]
async fn draining_turn_completion_adds_an_attach_button() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_background".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_background".into(),
            item_id: "item-background".into(),
            delta: "Finished in the background.".into(),
        })
        .await
        .unwrap();
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_b"))
        .await
        .unwrap();

    let completed = AgentEvent::TurnCompleted {
        session_id: "thr_a".into(),
        turn_id: "turn_background".into(),
        status: TurnStatus::Completed,
        error: None,
    };
    engine.handle_agent_event(completed.clone()).await.unwrap();
    settle_background(&engine).await;

    let notification = channel.sent().last().unwrap().1.clone();
    assert_eq!(notification.title, "Codex · thr_a · Parser cleanup");
    assert!(notification.body.contains("background session"));
    assert_eq!(notification.status, agentix_core::ViewStatus::Background);
    assert_eq!(notification.actions.len(), 1);
    assert_eq!(notification.actions[0].label, "Attach");

    let sent_after_completion = channel.sent().len();
    engine.handle_agent_event(completed).await.unwrap();
    settle_background(&engine).await;
    assert_eq!(channel.sent().len(), sent_after_completion);

    click_action(
        &engine,
        "reattach-background",
        notification.actions[0].token.clone(),
    )
    .await;
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.as_str() == "attach:thr_a")
            .count(),
        2
    );
}

#[tokio::test]
async fn stream_and_working_timer_share_the_channel_interval_but_completion_flushes() {
    let channel = Arc::new(FakeChannel {
        streaming_interval: Some(std::time::Duration::from_secs(5)),
        ..FakeChannel::default()
    });
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "work"))
        .await
        .unwrap();
    let before = channel.updated().len();
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            item_id: "answer".into(),
            delta: "Buffered output".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        channel.updated().len(),
        before,
        "stream must respect the channel interval"
    );
    assert_eq!(
        engine.refresh_working_turns().await,
        0,
        "timer must not bypass stream pacing"
    );
    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
    assert_eq!(engine.refresh_working_turns().await, 1);
    assert!(
        channel
            .updated()
            .last()
            .unwrap()
            .1
            .body
            .contains("Buffered output")
    );
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    assert_eq!(channel.updated().len(), before + 2);
    assert!(channel.updated().last().unwrap().1.actions.is_empty());
}

#[path = "support/topic_help.rs"]
mod topic_help;

#[path = "support/topic_watch.rs"]
mod topic_watch;

#[path = "support/service_notices.rs"]
mod service_notices;

#[path = "support/task_board.rs"]
mod task_board;

#[path = "support/task_notification_routes.rs"]
mod task_notification_routes;

#[tokio::test]
async fn registry_attachment_persists_qualified_identity_for_unambiguous_input() {
    let pi = Arc::new(FakeAgent::new());
    let registry = Arc::new(
        agentix_core::AgentRegistry::new(vec![(agentix_core::AgentKind::Pi, pi)]).unwrap(),
    );
    let state = SqliteState::in_memory().await.unwrap();
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(registry, state.clone(), vec![channel]);
    engine
        .handle_inbound(inbound("chat", "/attach thr_a"))
        .await
        .unwrap();
    assert_eq!(
        state.list_bindings().await.unwrap()[0].1.as_str(),
        "pi:thr_a"
    );
}

#[tokio::test]
async fn legacy_bindings_migrate_atomically_and_require_an_owner() {
    let state = SqliteState::in_memory().await.unwrap();
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat");
    state
        .attach(&chat, &SessionId::new("native"))
        .await
        .unwrap();
    assert!(state.qualify_sessions(None).await.is_err());
    assert_eq!(state.list_bindings().await.unwrap()[0].1.as_str(), "native");
    state
        .qualify_sessions(Some(agentix_core::AgentKind::Pi))
        .await
        .unwrap();
    state.qualify_sessions(None).await.unwrap();
    assert_eq!(
        state.list_bindings().await.unwrap()[0].1.as_str(),
        "pi:native"
    );
}

#[tokio::test]
async fn session_operations_reject_mutations_but_allow_history_for_read_only_hosts() {
    use agentix_core::SessionOperations;
    let mut agent = FakeAgent::new();
    agent.read_only = true;
    let agent = Arc::new(agent);
    let operations = SessionOperations::new(agent.clone());
    let session = SessionId::new("thr_a");
    assert!(operations.send(&session, "hello", None).await.is_err());
    assert!(operations.stop(&session, "turn").await.is_err());
    assert!(
        operations
            .command(&session, SessionCommand::Compact)
            .await
            .is_err()
    );
    assert!(agent.calls().is_empty());
    assert_eq!(
        operations
            .history(&session, None, 5)
            .await
            .unwrap()
            .turns
            .len(),
        1
    );
}

#[tokio::test]
async fn session_operation_results_remain_typed_until_the_control_boundary() {
    use agentix_core::{SessionOperation, SessionOperationResult, SessionOperations};
    let agent = Arc::new(FakeAgent::new());
    let operations = SessionOperations::new(agent.clone());
    let result = operations
        .execute(SessionOperation::Send {
            session: SessionId::new("thr_a"),
            text: "hello".into(),
            expected_turn: None,
        })
        .await
        .unwrap();
    assert_eq!(
        result,
        SessionOperationResult::Started {
            turn_id: "turn_new".into()
        }
    );
    assert_eq!(agent.calls(), ["start:thr_a:hello"]);
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        serde_json::json!({"turn_id":"turn_new"})
    );
}

#[tokio::test]
async fn registry_routes_events_without_polling_host_lifecycle() {
    let agent = Arc::new(FakeAgent::new());
    let _registry =
        agentix_core::AgentRegistry::new(vec![(agentix_core::AgentKind::Pi, agent.clone())])
            .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    assert_eq!(
        agent
            .refresh_count
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[tokio::test]
async fn an_event_gap_expires_old_actions_and_recovers_the_latest_bound_history() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_live".into(),
            item_id: "item".into(),
            delta: "old partial output".into(),
        })
        .await
        .unwrap();
    let old_token = channel.sent().last().unwrap().1.actions[0].token.clone();
    {
        let mut history = agent.history_turns.lock().unwrap();
        history[0].id = "turn_live".into();
        history[0].agent_text = Some("recovered final output".into());
        history[0].status = TurnStatus::Completed;
    }
    engine.recover_event_gap().await.unwrap();
    let result = engine
        .handle_inbound(InboundEnvelope::action(
            "stale",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner-42",
            old_token,
        ))
        .await;
    assert!(matches!(result, Err(EngineError::InvalidAction)));
    assert!(
        channel
            .updated()
            .iter()
            .any(|(_, view)| view.body.contains("recovered final output"))
    );
}

#[tokio::test]
async fn pending_session_input_does_not_lock_other_conversations_during_delivery() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Arc::new(Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    ));
    for (chat, session) in [("chat-a", "thr_a"), ("chat-b", "thr_b")] {
        engine
            .handle_inbound(inbound(chat, &format!("/attach {session}")))
            .await
            .unwrap();
        engine
            .handle_inbound(inbound(chat, "/rename"))
            .await
            .unwrap();
    }
    let entered = tokio_util::sync::CancellationToken::new();
    let release = tokio_util::sync::CancellationToken::new();
    *channel.next_send_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    let first = tokio::spawn({
        let engine = engine.clone();
        async move { engine.handle_inbound(inbound("chat-a", "First name")).await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), entered.cancelled())
        .await
        .unwrap();
    let independent = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        engine.handle_inbound(inbound("chat-b", "Second name")),
    )
    .await;
    release.cancel();
    first.await.unwrap().unwrap();
    independent
        .expect("pending input state must not be held across IM delivery")
        .unwrap();
    assert!(
        agent
            .calls()
            .contains(&"command:thr_b:Rename(Some(\"Second name\"))".to_owned())
    );
}

#[tokio::test]
async fn dispatch_recomputes_bindings_between_consecutive_transfers() {
    use agentix_core::{DispatchQueue, EngineWork};
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel],
    );
    for (chat, command) in [("chat-a", "/attach thr_a"), ("chat-b", "/attach thr_b")] {
        engine.handle_inbound(inbound(chat, command)).await.unwrap();
    }
    let mut queue = DispatchQueue::new(8, 4);
    for (chat, command) in [
        ("chat-a", "/attach thr_b"),
        ("chat-a", "/attach thr_a"),
        ("chat-b", "/current"),
    ] {
        queue
            .try_push(EngineWork::Inbound(inbound(chat, command)))
            .unwrap();
    }
    queue
        .try_push(EngineWork::Event(AgentEvent::QueueChanged {
            session_id: "thr_a".into(),
        }))
        .unwrap();
    let snapshot = engine.dispatch_snapshot().await;
    let first = queue.next_ready(|work| snapshot.scope(work)).unwrap();
    assert!(
        queue.next_ready(|work| snapshot.scope(work)).is_none(),
        "transfer must fence old and new sessions and displaced chat"
    );
    engine.execute_work(first.work).await.unwrap();
    queue.finish(first.id);
    let snapshot = engine.dispatch_snapshot().await;
    let second = queue.next_ready(|work| snapshot.scope(work)).unwrap();
    let detached = queue
        .next_ready(|work| snapshot.scope(work))
        .expect("displaced chat no longer owns the transferred session");
    assert!(
        matches!(detached.work, EngineWork::Inbound(ref envelope) if envelope.conversation.conversation_id == "chat-b")
    );
    assert!(
        queue.next_ready(|work| snapshot.scope(work)).is_none(),
        "event for the second attachment must wait for its binding"
    );
    engine.execute_work(second.work).await.unwrap();
    queue.finish(second.id);
    let snapshot = engine.dispatch_snapshot().await;
    assert!(matches!(
        queue.next_ready(|work| snapshot.scope(work)).unwrap().work,
        EngineWork::Event(_)
    ));
}

#[tokio::test]
async fn dispatch_fork_fences_early_new_session_events_only_on_its_backend() {
    use agentix_core::{AgentKind, AgentRegistry, DispatchQueue, EngineWork};
    let registry = AgentRegistry::new(vec![
        (
            AgentKind::Pi,
            Arc::new(FakeAgent::new()) as Arc<dyn AgentAdapter>,
        ),
        (
            AgentKind::Omp,
            Arc::new(FakeAgent::new()) as Arc<dyn AgentAdapter>,
        ),
    ])
    .unwrap();
    let engine = Engine::new(
        Arc::new(registry),
        SqliteState::in_memory().await.unwrap(),
        vec![Arc::new(FakeChannel::default())],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach pi:thr_a"))
        .await
        .unwrap();
    let mut queue = DispatchQueue::new(4, 4);
    queue
        .try_push(EngineWork::Inbound(inbound("chat-a", "/fork")))
        .unwrap();
    for session in ["pi:unknown-replacement", "omp:independent"] {
        queue
            .try_push(EngineWork::Event(AgentEvent::QueueChanged {
                session_id: session.into(),
            }))
            .unwrap();
    }
    let snapshot = engine.dispatch_snapshot().await;
    let fork = queue.next_ready(|work| snapshot.scope(work)).unwrap();
    let independent = queue.next_ready(|work| snapshot.scope(work)).unwrap();
    assert!(
        matches!(independent.work, EngineWork::Event(AgentEvent::QueueChanged { ref session_id }) if session_id == "omp:independent")
    );
    assert!(queue.next_ready(|work| snapshot.scope(work)).is_none());
    queue.finish(fork.id);
    assert!(queue.next_ready(|work| snapshot.scope(work)).is_some());
}

#[tokio::test]
async fn dispatch_session_switch_recovery_fences_replacement_events_in_both_orders() {
    use agentix_core::{AgentKind, AgentRegistry, DispatchQueue, EngineWork};
    for attached in [true, false] {
        for recovery_first in [true, false] {
            let registry = AgentRegistry::new(vec![
                (
                    AgentKind::Pi,
                    Arc::new(FakeAgent::new()) as Arc<dyn AgentAdapter>,
                ),
                (
                    AgentKind::Omp,
                    Arc::new(FakeAgent::new()) as Arc<dyn AgentAdapter>,
                ),
            ])
            .unwrap();
            let engine = Engine::new(
                Arc::new(registry),
                SqliteState::in_memory().await.unwrap(),
                vec![Arc::new(FakeChannel::default())],
            );
            if attached {
                engine
                    .handle_inbound(inbound("chat-a", "/attach pi:thr_a"))
                    .await
                    .unwrap();
            }
            let recovery =
                EngineWork::SessionSwitch(ConversationRef::new(ChannelKind::Telegram, "chat-a"));
            let event = EngineWork::Event(AgentEvent::QueueChanged {
                session_id: "pi:replacement".into(),
            });
            let mut queue = DispatchQueue::new(4, 4);
            let work = if recovery_first {
                [recovery, event]
            } else {
                [event, recovery]
            };
            for item in work {
                queue.try_push(item).unwrap();
            }
            queue
                .try_push(EngineWork::Event(AgentEvent::QueueChanged {
                    session_id: "omp:independent".into(),
                }))
                .unwrap();
            let snapshot = engine.dispatch_snapshot().await;
            let first = queue.next_ready(|work| snapshot.scope(work)).unwrap();
            if attached {
                let independent = queue.next_ready(|work| snapshot.scope(work)).unwrap();
                assert!(
                    matches!(independent.work,
                    EngineWork::Event(AgentEvent::QueueChanged { ref session_id })
                    if session_id == "omp:independent"),
                    "replacement work must wait while other backends remain independent"
                );
                queue.finish(independent.id);
            }
            assert!(
                queue.next_ready(|work| snapshot.scope(work)).is_none(),
                "recovery and replacement events must never overlap"
            );
            queue.finish(first.id);
            assert!(queue.next_ready(|work| snapshot.scope(work)).is_some());
        }
    }
}

#[tokio::test]
async fn dispatch_scopes_opaque_attach_actions_without_consuming_their_authorization() {
    use agentix_core::{DispatchQueue, EngineWork};
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-b", "/attach thr_b"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/sessions"))
        .await
        .unwrap();
    let token = channel.sent().last().unwrap().1.actions[0].token.clone();
    let mut queue = DispatchQueue::new(4, 4);
    queue
        .try_push(EngineWork::Event(AgentEvent::QueueChanged {
            session_id: "thr_b".into(),
        }))
        .unwrap();
    queue
        .try_push(EngineWork::Inbound(InboundEnvelope::action(
            "attach-button",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            token,
        )))
        .unwrap();
    queue
        .try_push(EngineWork::Inbound(inbound("chat-b", "/current")))
        .unwrap();
    queue
        .try_push(EngineWork::Event(AgentEvent::QueueChanged {
            session_id: "thr_a".into(),
        }))
        .unwrap();
    let snapshot = engine.dispatch_snapshot().await;
    let old = queue.next_ready(|work| snapshot.scope(work)).unwrap();
    assert!(
        matches!(queue.next_ready(|work| snapshot.scope(work)).unwrap().work, EngineWork::Event(AgentEvent::QueueChanged { ref session_id }) if session_id == "thr_a")
    );
    assert!(queue.next_ready(|work| snapshot.scope(work)).is_none());
    queue.finish(old.id);
    let action = queue.next_ready(|work| snapshot.scope(work)).unwrap();
    assert!(
        queue.next_ready(|work| snapshot.scope(work)).is_none(),
        "button must reserve the displaced conversation"
    );
    engine
        .execute_work(action.work)
        .await
        .expect("routing inspection must not consume the action token");
}

#[tokio::test]
async fn shutdown_preparation_finishes_all_local_state_before_any_im_io() {
    use tokio_util::sync::CancellationToken;
    let state = SqliteState::in_memory().await.unwrap();
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        state.clone(),
        vec![channel.clone()],
    );
    for (chat, session) in [("chat-a", "thr_a"), ("chat-b", "thr_b")] {
        engine
            .handle_inbound(inbound(chat, &format!("/attach {session}")))
            .await
            .unwrap();
    }
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    *channel.next_menu_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    let prepared = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        engine.prepare_shutdown_notifications(),
    )
    .await;
    release.cancel();
    let notifications = prepared
        .expect("local shutdown preparation waited for IM")
        .unwrap();
    assert_eq!(notifications.len(), 2);
    assert!(!entered.is_cancelled());
    assert_eq!(state.list_bindings().await.unwrap().len(), 2);
    // The durable bindings survive, but every in-memory route is detached even
    // when no shutdown notification can be delivered.
    for chat in ["chat-a", "chat-b"] {
        assert!(matches!(
            engine.handle_inbound(inbound(chat, "/current")).await,
            Err(EngineError::NoCurrentSession)
        ));
    }
}

async fn refresh_and_deliver_tasks(engine: &Engine) -> Result<(), agentix_core::EngineError> {
    engine.refresh_task_board().await?;
    loop {
        let batch = engine.claim_task_notifications(32).await?;
        if batch.is_empty() {
            return Ok(());
        }
        for notification in batch {
            engine.deliver_task_notification(notification).await?;
        }
    }
}

#[tokio::test]
async fn bot_identity_switch_invalidates_only_its_channel_before_restoration() {
    for kind in [
        ChannelKind::Telegram,
        ChannelKind::Feishu,
        ChannelKind::Slack,
    ] {
        let directory = tempdir().unwrap();
        let path = directory.path().join("state.sqlite3");
        let state = SqliteState::open(&path).await.unwrap();
        let conversation = ConversationRef::new(kind, "old-chat");
        let other_kind = if kind == ChannelKind::Slack {
            ChannelKind::Feishu
        } else {
            ChannelKind::Slack
        };
        let other = ConversationRef::new(other_kind, "other-chat");
        let agent = Arc::new(FakeAgent::new());
        let channel = Arc::new(FakeChannel {
            channel_kind: Some(kind),
            bot_identity: Some("bot-a".into()),
            ..FakeChannel::default()
        });
        let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
        engine.restore_bindings_deferred().await.unwrap();
        state
            .attach(&conversation, &SessionId::new("thr_a"))
            .await
            .unwrap();
        state
            .attach(&other, &SessionId::new("other-session"))
            .await
            .unwrap();
        drop(engine);
        drop(state);
        let state = SqliteState::open(&path).await.unwrap();
        let same = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
        assert_eq!(
            same.restore_bindings_deferred()
                .await
                .unwrap()
                .restored_count(),
            1
        );
        state
            .reject_overloaded("test-consumer", &conversation, "old-event", 1)
            .await
            .unwrap();
        drop(same);
        drop(state);
        let state = SqliteState::open(&path).await.unwrap();
        let changed = Arc::new(FakeChannel {
            channel_kind: Some(kind),
            bot_identity: Some("bot-b".into()),
            ..FakeChannel::default()
        });
        let restarted = Engine::new(agent.clone(), state.clone(), vec![changed.clone()]);
        assert_eq!(restarted.restore_bindings().await.unwrap(), 0);
        assert!(changed.sent().is_empty());
        assert!(
            state
                .claim_notifications("test-consumer", i64::MAX / 2, 60, 10)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(state.current_session(&conversation).await.unwrap(), None);
        assert_eq!(
            state.current_session(&other).await.unwrap(),
            Some(SessionId::new("other-session"))
        );
        // Switching back must not revive the stale route.
        let back = Engine::new(agent, state.clone(), vec![channel]);
        assert_eq!(back.restore_bindings().await.unwrap(), 0);
    }
}

#[tokio::test]
async fn unknown_legacy_bot_is_detached_but_identity_failure_preserves_state() {
    let state = SqliteState::in_memory().await.unwrap();
    let conversation = ConversationRef::new(ChannelKind::Telegram, "old-chat");
    state
        .attach(&conversation, &SessionId::new("thr_a"))
        .await
        .unwrap();
    let failed = Arc::new(FakeChannel {
        fail_identity: true,
        ..FakeChannel::default()
    });
    let engine = Engine::new(Arc::new(FakeAgent::new()), state.clone(), vec![failed]);
    assert!(engine.restore_bindings_deferred().await.is_err());
    assert!(
        state
            .current_session(&conversation)
            .await
            .unwrap()
            .is_some()
    );
    let known = Arc::new(FakeChannel {
        bot_identity: Some("bot-a".into()),
        ..FakeChannel::default()
    });
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        state.clone(),
        vec![known.clone()],
    );
    assert_eq!(engine.restore_bindings().await.unwrap(), 0);
    assert!(known.sent().is_empty());
}

#[tokio::test]
async fn reload_background_notifications_toggle_without_losing_owners_or_deduplication() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let mut engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/help"))
        .await
        .unwrap();
    let initial = channel.sent().len();
    let mut notices = 0;
    for (enabled, turn, expected) in [
        (false, "off", 0),
        (true, "on", 1),
        (true, "on", 1),
        (false, "off2", 1),
        (true, "on2", 2),
    ] {
        let mut next = Engine::new(agent.clone(), state.clone(), vec![channel.clone()])
            .with_background_turn_notifications(enabled);
        next.inherit_runtime(&engine);
        engine = next;
        engine
            .handle_agent_event(AgentEvent::TurnCompleted {
                session_id: "thr_b".into(),
                turn_id: turn.into(),
                status: TurnStatus::Completed,
                error: None,
            })
            .await
            .unwrap();
        settle_background(&engine).await;
        notices = expected;
        assert_eq!(channel.sent().len(), initial + notices);
    }
    assert_eq!(notices, 2);
}

#[tokio::test]
async fn reload_output_policy_changes_rendered_sections_during_a_live_turn() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let mut engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "live".into(),
            item_id: "answer".into(),
            delta: "Still working".into(),
        })
        .await
        .unwrap();
    for (index, visible) in [true, false, true].into_iter().enumerate() {
        let mut next = Engine::new(agent.clone(), state.clone(), vec![channel.clone()])
            .with_output(agentix_core::OutputConfig {
                show_reasoning: visible,
                show_tool_calls: visible,
            });
        next.inherit_runtime(&engine);
        engine = next;
        for (kind, text) in [
            ("reasoning", "Think carefully"),
            ("commandExecution", "cargo test"),
        ] {
            engine
                .handle_agent_event(AgentEvent::ItemCompleted {
                    session_id: "thr_a".into(),
                    turn_id: "live".into(),
                    item: ItemSummary {
                        id: format!("{kind}-{index}"),
                        kind: kind.into(),
                        text: Some(format!("{text}-{index}")),
                        status: Some("completed".into()),
                    },
                })
                .await
                .unwrap();
        }
        engine
            .handle_agent_event(AgentEvent::TurnCompleted {
                session_id: "thr_a".into(),
                turn_id: "live".into(),
                status: TurnStatus::Completed,
                error: None,
            })
            .await
            .unwrap();
        let updated = channel.updated();
        let view = &updated.last().unwrap().1;
        assert!(view.body.contains("Still working"));
        assert_eq!(
            view.body.contains(&format!("Think carefully-{index}")),
            visible
        );
        assert_eq!(view.body.contains(&format!("cargo test-{index}")), visible);
    }
}

#[tokio::test]
async fn reload_task_board_preserves_pending_action_input() {
    let (_dir, service, id) = task_fixture().await;
    let channel = Arc::new(FakeChannel::default());
    let agent = Arc::new(FakeAgent::new());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()])
        .with_task_board(service.clone());
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", &format!("/task {id}")))
        .await
        .unwrap();
    let token = channel
        .sent()
        .last()
        .unwrap()
        .1
        .actions
        .iter()
        .find(|a| a.label == "Block")
        .unwrap()
        .token
        .clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "block-before-reload",
            ConversationRef::new(ChannelKind::Telegram, "chat-a"),
            "owner",
            token,
        ))
        .await
        .unwrap();
    let mut next = Engine::new(agent, state, vec![channel]).with_task_board(service.clone());
    next.inherit_runtime(&engine);
    next.handle_inbound(inbound("chat-a", "Reason after reload"))
        .await
        .unwrap();
    let snapshot = service.store().snapshot().await.unwrap();
    assert_eq!(snapshot.tasks[0].status.to_string(), "BLOCKED");
    assert_eq!(
        snapshot.tasks[0].reason.as_deref(),
        Some("Reason after reload")
    );
}

#[tokio::test]
async fn reload_task_board_enable_disable_changes_help_and_commands() {
    let (_dir, service, _) = task_fixture().await;
    let channel = Arc::new(FakeChannel::default());
    let agent = Arc::new(FakeAgent::new());
    let state = SqliteState::in_memory().await.unwrap();
    let mut engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    for enabled in [true, false, true] {
        let mut next = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
        if enabled {
            next = next.with_task_board(service.clone());
        }
        next.inherit_runtime(&engine);
        engine = next;
        engine
            .handle_inbound(InboundEnvelope::text(
                uuid::Uuid::new_v4().to_string(),
                ConversationRef::new(ChannelKind::Telegram, "chat-a"),
                "owner",
                "/help",
            ))
            .await
            .unwrap();
        assert_eq!(
            channel.sent().last().unwrap().1.body.contains("/dashboard"),
            enabled
        );
        let result = engine
            .handle_inbound(InboundEnvelope::text(
                uuid::Uuid::new_v4().to_string(),
                ConversationRef::new(ChannelKind::Telegram, "chat-a"),
                "owner",
                "/dashboard",
            ))
            .await;
        if enabled {
            result.unwrap();
            assert_eq!(channel.sent().last().unwrap().1.title, "Dashboard");
        } else {
            assert!(result.unwrap_err().to_string().contains("not configured"));
        }
    }
}

#[tokio::test]
async fn configured_tmux_routes_commands_and_rejects_rmux() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_multiplexer_kind(agentix_core::MultiplexerKind::Tmux);
    engine
        .handle_inbound(inbound("tmux-chat", "/tmux"))
        .await
        .unwrap();
    assert!(agent.calls().iter().any(|c| c == "mux-snapshot:auto"));
    let count = agent.calls().len();
    let error = engine
        .handle_inbound(inbound("wrong-chat", "/rmux"))
        .await
        .unwrap_err();
    assert_eq!(agent.calls().len(), count);
    assert!(error.to_string().contains("tmux"));
    let menu = agentix_core::command_menu_for(false, agentix_core::MultiplexerKind::Tmux);
    assert!(menu.commands.iter().any(|c| c.name == "tmux"));
    assert!(!menu.commands.iter().any(|c| c.name == "rmux"));
}

#[tokio::test]
async fn multiplexer_creates_shell_then_selects_agent_for_exact_pane() {
    use agentix_core::{AgentKind, MultiplexerKind};
    for mux in [MultiplexerKind::Rmux, MultiplexerKind::Tmux] {
        for (navigation, target) in [
            (vec!["+ Session"], "NewSession"),
            (vec!["Select", "+ Window"], "NewWindow"),
            (vec!["Select", "Select", "Split ↔"], "SplitPane"),
            (vec!["Select", "Select", "Split ↕"], "SplitPane"),
            (vec!["Select", "Select", "Run agent"], "ExistingPane"),
        ] {
            for selected in [
                AgentKind::Codex,
                AgentKind::Claude,
                AgentKind::Pi,
                AgentKind::Omp,
            ] {
                check_pane_agent_choice(mux, &navigation, target, selected).await;
            }
        }
    }
}

async fn check_pane_agent_choice(
    mux: agentix_core::MultiplexerKind,
    navigation: &[&str],
    target: &str,
    selected: agentix_core::AgentKind,
) {
    use agentix_core::{AgentKind, AgentRegistry};
    let agents = [
        AgentKind::Codex,
        AgentKind::Claude,
        AgentKind::Pi,
        AgentKind::Omp,
    ]
    .map(|kind| (kind, Arc::new(FakeAgent::new())));
    let registry = AgentRegistry::new(
        agents
            .iter()
            .map(|(kind, agent)| (*kind, agent.clone() as Arc<dyn AgentAdapter>))
            .collect(),
    )
    .unwrap();
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(registry),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_multiplexer_kind(mux);
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", &format!("/{mux} codex")))
        .await
        .unwrap();
    for (i, label) in navigation.iter().enumerate() {
        let token = channel
            .sent()
            .iter()
            .rev()
            .flat_map(|(_, view)| &view.actions)
            .find(|a| a.label == *label)
            .unwrap_or_else(|| panic!("missing {label}"))
            .token
            .clone();
        engine
            .handle_inbound(InboundEnvelope::action(
                format!("navigate-{i}"),
                conversation.clone(),
                "owner",
                token,
            ))
            .await
            .unwrap();
    }
    if target != "ExistingPane" {
        let view = channel.sent().last().unwrap().1.clone();
        let token = view
            .actions
            .iter()
            .find(|a| a.label == "Create")
            .unwrap()
            .token
            .clone();
        engine
            .handle_inbound(InboundEnvelope::action(
                "confirm-create",
                conversation.clone(),
                "owner",
                token,
            ))
            .await
            .unwrap();
    }
    let creations: Vec<_> = agents[0]
        .1
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("mux-mutate:"))
        .collect();
    if target == "ExistingPane" {
        assert!(creations.is_empty());
    } else {
        assert_eq!(creations.len(), 1);
        assert!(creations[0].contains(target));
        assert!(
            creations[0].contains("launch_agent: false"),
            "must create an empty shell first: {creations:?}"
        );
    }
    let picker = channel.sent().last().unwrap().1.clone();
    for (kind, _) in &agents {
        assert!(
            picker
                .actions
                .iter()
                .any(|a| a.label == kind.display_name())
        );
    }
    let selected_agent = &agents.iter().find(|(kind, _)| *kind == selected).unwrap().1;
    check_pane_agent_launch(&engine, &picker, selected_agent, selected, target).await;
}

async fn check_pane_agent_launch(
    engine: &Engine,
    picker: &OutboundView,
    selected_agent: &FakeAgent,
    selected: agentix_core::AgentKind,
    target: &str,
) {
    let conversation = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    let token = picker
        .actions
        .iter()
        .find(|a| a.label == selected.display_name())
        .unwrap()
        .token
        .clone();
    let other = picker
        .actions
        .iter()
        .find(|a| a.label != selected.display_name())
        .unwrap()
        .token
        .clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "choose",
            conversation.clone(),
            "owner",
            token,
        ))
        .await
        .unwrap();
    let expected_pane = if target == "ExistingPane" {
        "%2"
    } else {
        "%new"
    };
    let calls = selected_agent.calls();
    assert!(
        calls.iter().any(|c| c.contains("ExistingPane")
            && c.contains(expected_pane)
            && c.contains("launch_agent: true")),
        "{calls:?}"
    );
    engine
        .handle_inbound(inbound("chat-a", "hello selected agent"))
        .await
        .unwrap();
    assert!(
        selected_agent
            .calls()
            .iter()
            .any(|c| c == "start:thr_mux_new:hello selected agent")
    );
    assert!(
        engine
            .handle_inbound(InboundEnvelope::action(
                "reuse-choice",
                conversation,
                "owner",
                other
            ))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn disabled_multiplexer_has_no_commands_or_workspace_access() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_multiplexer_kind(None);
    for command in ["/rmux", "/tmux"] {
        let error = engine
            .handle_inbound(inbound("disabled-mux", command))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("unavailable"));
    }
    assert!(!agent.calls().iter().any(|call| call.starts_with("mux-")));
    engine
        .handle_inbound(inbound("disabled-mux", "/help"))
        .await
        .unwrap();
    assert!(
        channel
            .sent()
            .iter()
            .all(|(_, view)| !view.body.contains("/rmux") && !view.body.contains("/tmux"))
    );
    for attached in [false, true] {
        let menu = agentix_core::command_menu_for(attached, None);
        assert!(
            menu.commands
                .iter()
                .all(|c| c.name != "rmux" && c.name != "tmux")
        );
        assert!(menu.commands.iter().any(|c| c.name == "sessions"));
    }
}

#[path = "support/workspace_directories.rs"]
mod workspace_directory_tests;
#[path = "support/workspace_topics.rs"]
mod workspace_topics;

#[path = "support/picker_titles.rs"]
mod picker_titles;

#[tokio::test]
async fn new_session_waits_through_exit_and_drains_gap_messages_in_order() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/new"))
        .await
        .unwrap();
    assert!(state.session_switch(&chat).await.unwrap().is_some());
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "first"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "second"))
        .await
        .unwrap();
    assert!(!agent.calls().iter().any(|c| c.starts_with("start:")));
    engine
        .handle_agent_event(AgentEvent::SessionReplaced {
            session_id: "thr_a".into(),
            replacement_session_id: "thr_b".into(),
            client_id: "host".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        state.current_session(&chat).await.unwrap(),
        Some(SessionId::new("thr_b"))
    );
    assert!(agent.calls().contains(&"start:thr_b:first".into()));
    assert!(!agent.calls().contains(&"start:thr_b:second".into()));
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_b".into(),
            turn_id: "turn_new".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    assert!(agent.calls().contains(&"start:thr_b:second".into()));
    assert!(
        !channel
            .sent()
            .iter()
            .any(|(_, v)| v.body.contains("detached automatically"))
    );
}

#[tokio::test]
async fn native_new_session_follows_only_matching_client_and_honors_manual_detach() {
    let agent = Arc::new(FakeAgent::new());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state.clone(), vec![Arc::new(FakeChannel::default())]);
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionSwitchStarted {
            session_id: "thr_a".into(),
            client_id: "host".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionReplaced {
            session_id: "thr_a".into(),
            replacement_session_id: "thr_b".into(),
            client_id: "other-host".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        state.current_session(&chat).await.unwrap(),
        Some(SessionId::new("thr_a"))
    );
    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionReplaced {
            session_id: "thr_a".into(),
            replacement_session_id: "thr_b".into(),
            client_id: "host".into(),
        })
        .await
        .unwrap();
    assert_eq!(state.current_session(&chat).await.unwrap(), None);
}

#[tokio::test]
async fn new_session_timeout_clears_flow_and_late_replacement_cannot_attach() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/new"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "saved prompt"))
        .await
        .unwrap();
    let mut switch = state.session_switch(&chat).await.unwrap().unwrap();
    switch.deadline = 0;
    state.save_session_switch(&mut switch).await.unwrap();
    engine.refresh_session_switch(&chat).await.unwrap();
    assert!(state.session_switch(&chat).await.unwrap().is_none());
    engine
        .handle_inbound(inbound("chat-a", "/queue"))
        .await
        .unwrap();
    assert!(
        channel
            .sent()
            .iter()
            .any(|(_, view)| view.body.contains("saved prompt"))
    );
    engine
        .handle_agent_event(AgentEvent::SessionReplaced {
            session_id: "thr_a".into(),
            replacement_session_id: "thr_b".into(),
            client_id: "host".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        state.current_session(&chat).await.unwrap(),
        Some(SessionId::new("thr_a"))
    );
    assert!(!agent.calls().iter().any(|c| c.starts_with("start:")));
    engine
        .handle_inbound(inbound("chat-a", "after timeout"))
        .await
        .unwrap();
    assert!(state.session_switch(&chat).await.unwrap().is_none());
}

#[tokio::test]
async fn new_session_manual_attach_retains_old_queue_without_capturing_new_prompts() {
    let agent = Arc::new(FakeAgent::new());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(
        agent.clone(),
        state.clone(),
        vec![Arc::new(FakeChannel::default())],
    );
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/new"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "old queued"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_b"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "new direct"))
        .await
        .unwrap();
    assert!(agent.calls().contains(&"start:thr_b:new direct".into()));
    assert!(!agent.calls().contains(&"start:thr_b:old queued".into()));
    assert!(
        state
            .session_switch(&chat)
            .await
            .unwrap()
            .unwrap()
            .paused
            .is_some()
    );
}

#[tokio::test]
async fn new_session_retries_attachment_after_restart_without_replaying_uncertain_prompt() {
    let agent = Arc::new(FakeAgent::new());
    let state = SqliteState::in_memory().await.unwrap();
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/new"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "uncertain prompt"))
        .await
        .unwrap();
    agent
        .unavailable_attachments
        .lock()
        .unwrap()
        .push(SessionId::new("thr_b"));
    let _ = engine
        .handle_agent_event(AgentEvent::SessionReplaced {
            session_id: "thr_a".into(),
            replacement_session_id: "thr_b".into(),
            client_id: "host".into(),
        })
        .await;
    drop(engine);
    agent.unavailable_attachments.lock().unwrap().clear();
    agent.fail_next_start();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel]);
    engine.restore_bindings().await.unwrap();
    engine.refresh_session_switch(&chat).await.unwrap();
    assert_eq!(
        state.current_session(&chat).await.unwrap(),
        Some(SessionId::new("thr_b"))
    );
    assert!(state.session_switch(&chat).await.unwrap().unwrap().messages[0].sending);
    let calls = agent
        .calls()
        .iter()
        .filter(|c| c.starts_with("start:"))
        .count();
    engine
        .handle_inbound(inbound("chat-a", "/queue resume"))
        .await
        .unwrap();
    engine.refresh_session_switch(&chat).await.unwrap();
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|c| c.starts_with("start:"))
            .count(),
        calls
    );
}

#[tokio::test]
async fn new_session_duplicate_requests_and_events_do_not_repeat_delivery() {
    let agent = Arc::new(FakeAgent::new());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(
        agent.clone(),
        state.clone(),
        vec![Arc::new(FakeChannel::default())],
    );
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    for _ in 0..2 {
        engine
            .handle_inbound(inbound("chat-a", "/new"))
            .await
            .unwrap();
    }
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|c| c.as_str() == "command:thr_a:New")
            .count(),
        1
    );
    engine
        .handle_inbound(inbound("chat-a", "once"))
        .await
        .unwrap();
    for _ in 0..2 {
        engine
            .handle_agent_event(AgentEvent::SessionReplaced {
                session_id: "thr_a".into(),
                replacement_session_id: "thr_b".into(),
                client_id: "host".into(),
            })
            .await
            .unwrap();
    }
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|c| c.as_str() == "start:thr_b:once")
            .count(),
        1
    );
    assert_eq!(
        state.current_session(&chat).await.unwrap(),
        Some(SessionId::new("thr_b"))
    );
}

#[tokio::test]
async fn new_session_queue_limit_and_clear_preserve_the_pending_handoff() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/new"))
        .await
        .unwrap();
    for index in 0..101 {
        engine
            .handle_inbound(inbound("chat-a", &format!("queued {index}")))
            .await
            .unwrap();
    }
    let switch = state.session_switch(&chat).await.unwrap().unwrap();
    assert_eq!(switch.messages.len(), 100);
    assert_eq!(switch.messages.last().unwrap().text, "queued 99");
    assert!(
        channel
            .sent()
            .iter()
            .any(|(_, view)| view.body.contains("100 messages"))
    );
    engine
        .handle_inbound(inbound("chat-a", "/queue clear"))
        .await
        .unwrap();
    assert!(
        state
            .session_switch(&chat)
            .await
            .unwrap()
            .unwrap()
            .messages
            .is_empty()
    );
    engine
        .handle_agent_event(AgentEvent::SessionReplaced {
            session_id: "thr_a".into(),
            replacement_session_id: "thr_b".into(),
            client_id: "host".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        state.current_session(&chat).await.unwrap(),
        Some(SessionId::new("thr_b"))
    );
    assert!(!agent.calls().iter().any(|c| c.starts_with("start:")));
}

#[tokio::test]
async fn new_session_failure_from_old_client_cannot_pause_committed_replacement() {
    let agent = Arc::new(FakeAgent::new());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(
        agent.clone(),
        state.clone(),
        vec![Arc::new(FakeChannel::default())],
    );
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/new"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "first"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "second"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionReplaced {
            session_id: "thr_a".into(),
            replacement_session_id: "thr_b".into(),
            client_id: "host".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionSwitchFailed {
            session_id: "thr_a".into(),
            client_id: "host".into(),
            reason: "late terminal failure".into(),
        })
        .await
        .unwrap();
    assert!(
        state
            .session_switch(&chat)
            .await
            .unwrap()
            .unwrap()
            .paused
            .is_none()
    );
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_b".into(),
            turn_id: "turn_new".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    assert!(agent.calls().contains(&"start:thr_b:second".into()));
}

#[tokio::test]
async fn terminal_draft_requires_confirmation_for_prompt_and_new() {
    for request in ["remote prompt", "/new"] {
        for confirm in [true, false] {
            let agent = Arc::new(FakeAgent::new());
            *agent.terminal_draft.lock().unwrap() = Some("local\n草稿".into());
            let channel = Arc::new(FakeChannel::default());
            let engine = Engine::new(
                agent.clone(),
                SqliteState::in_memory().await.unwrap(),
                vec![channel.clone()],
            );
            engine
                .handle_inbound(inbound("chat-a", "/attach thr_a"))
                .await
                .unwrap();
            engine
                .handle_inbound(inbound("chat-a", request))
                .await
                .unwrap();
            let view = channel.sent().last().unwrap().1.clone();
            assert!(view.body.contains("草稿"));
            assert_eq!(
                view.actions
                    .iter()
                    .map(|a| a.label.as_str())
                    .collect::<Vec<_>>(),
                ["Clear and send", "Cancel sending"]
            );
            assert!(!agent.calls().iter().any(|c| c == "clear-draft"
                || c.starts_with("start:")
                || c == "command:thr_a:New"));
            let token = view.actions[usize::from(!confirm)].token.clone();
            engine
                .handle_inbound(InboundEnvelope::action(
                    "draft-choice",
                    ConversationRef::new(ChannelKind::Telegram, "chat-a"),
                    "owner",
                    token.clone(),
                ))
                .await
                .unwrap();
            assert_eq!(agent.calls().iter().any(|c| c == "clear-draft"), confirm);
            assert_eq!(
                agent
                    .calls()
                    .iter()
                    .any(|c| c.starts_with("start:") || c == "command:thr_a:New"),
                confirm
            );
            assert!(
                engine
                    .handle_inbound(InboundEnvelope::action(
                        "draft-replay",
                        ConversationRef::new(ChannelKind::Telegram, "chat-a"),
                        "owner",
                        token
                    ))
                    .await
                    .is_err()
            );
        }
    }
}

#[tokio::test]
async fn terminal_draft_changes_require_new_confirmation_and_attach_invalidates_it() {
    let agent = Arc::new(FakeAgent::new());
    *agent.terminal_draft.lock().unwrap() = Some("original".into());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "remote"))
        .await
        .unwrap();
    let token = channel.sent().last().unwrap().1.actions[0].token.clone();
    *agent.terminal_draft.lock().unwrap() = Some("edited locally".into());
    engine
        .handle_inbound(InboundEnvelope::action(
            "confirm-old",
            chat.clone(),
            "owner",
            token,
        ))
        .await
        .unwrap();
    let view = channel.sent().last().unwrap().1.clone();
    assert!(view.body.contains("edited locally"));
    assert!(
        !agent
            .calls()
            .iter()
            .any(|c| c == "clear-draft" || c.starts_with("start:"))
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_b"))
        .await
        .unwrap();
    assert!(
        engine
            .handle_inbound(InboundEnvelope::action(
                "confirm-after-attach",
                chat,
                "owner",
                view.actions[0].token.clone()
            ))
            .await
            .is_err()
    );
    assert_eq!(
        agent.terminal_draft.lock().unwrap().as_deref(),
        Some("edited locally")
    );
}

#[tokio::test]
async fn terminal_draft_keeps_switch_queue_until_confirmation_or_cancellation() {
    for choice in 0..3 {
        let confirm = choice == 0;
        let agent = Arc::new(FakeAgent::new());
        let channel = Arc::new(FakeChannel::default());
        let state = SqliteState::in_memory().await.unwrap();
        let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
        let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
        engine
            .handle_inbound(inbound("chat-a", "/attach thr_a"))
            .await
            .unwrap();
        engine
            .handle_inbound(inbound("chat-a", "/new"))
            .await
            .unwrap();
        engine
            .handle_inbound(inbound("chat-a", "first"))
            .await
            .unwrap();
        *agent.terminal_draft.lock().unwrap() = Some("local".into());
        engine
            .handle_agent_event(AgentEvent::SessionReplaced {
                session_id: "thr_a".into(),
                replacement_session_id: "thr_b".into(),
                client_id: "host".into(),
            })
            .await
            .unwrap();
        let queue = state.session_switch(&chat).await.unwrap().unwrap();
        assert_eq!(queue.messages.len(), 1);
        assert!(!queue.messages[0].sending);
        drop(engine);
        let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
        engine.restore_bindings().await.unwrap();
        engine.refresh_session_switch(&chat).await.unwrap();
        let token = channel
            .sent()
            .iter()
            .rev()
            .find(|(_, v)| v.title == "Terminal draft")
            .unwrap()
            .1
            .actions[usize::from(!confirm)]
        .token
        .clone();
        if choice == 2 {
            engine
                .handle_inbound(inbound("chat-a", "/cancel"))
                .await
                .unwrap();
        } else {
            engine
                .handle_inbound(InboundEnvelope::action(
                    "choice",
                    chat.clone(),
                    "owner",
                    token,
                ))
                .await
                .unwrap();
        }
        let queue = state.session_switch(&chat).await.unwrap();
        assert!(queue.is_none_or(|q| q.messages.is_empty()));
        assert_eq!(
            agent
                .calls()
                .iter()
                .filter(|c| *c == "start:thr_b:first")
                .count(),
            usize::from(confirm)
        );
    }
}

#[tokio::test]
async fn terminal_input_failure_is_reported_in_im_without_sending() {
    let agent = Arc::new(FakeAgent::new());
    *agent.terminal_error.lock().unwrap() = Some("Cannot read the entire Codex input box".into());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    assert!(
        engine
            .handle_inbound(inbound("chat-a", "/new"))
            .await
            .is_err()
    );
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .body
            .contains("Cannot read the entire Codex input box")
    );
    assert!(!agent.calls().contains(&"command:thr_a:New".into()));
}

#[tokio::test]
async fn new_after_timeout_confirms_draft_without_old_gap_queue() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/new"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "queued"))
        .await
        .unwrap();
    let mut switch = state.session_switch(&chat).await.unwrap().unwrap();
    switch.deadline = 0;
    state.save_session_switch(&mut switch).await.unwrap();
    engine.refresh_session_switch(&chat).await.unwrap();
    *agent.terminal_draft.lock().unwrap() = Some("/new\n".into());
    engine
        .handle_inbound(InboundEnvelope::text(
            uuid::Uuid::new_v4().to_string(),
            chat.clone(),
            "owner",
            "/new",
        ))
        .await
        .unwrap();
    let token = channel.sent().last().unwrap().1.actions[0].token.clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "confirm-retry",
            chat.clone(),
            "owner",
            token,
        ))
        .await
        .unwrap();
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|c| *c == "command:thr_a:New")
            .count(),
        2
    );
    let switch = state.session_switch(&chat).await.unwrap().unwrap();
    assert!(switch.paused.is_none());
    assert!(switch.messages.is_empty());
    *agent.terminal_draft.lock().unwrap() = Some("preserve while switching".into());
    engine
        .handle_inbound(InboundEnvelope::text(
            uuid::Uuid::new_v4().to_string(),
            chat.clone(),
            "owner",
            "/new",
        ))
        .await
        .unwrap();
    assert!(channel.sent().last().unwrap().1.actions.is_empty());
    assert_eq!(
        agent.terminal_draft.lock().unwrap().as_deref(),
        Some("preserve while switching")
    );
}

#[tokio::test]
async fn new_session_deadline_is_thirty_seconds() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state.clone(), vec![channel]);
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    engine
        .handle_inbound(inbound("chat-a", "/new"))
        .await
        .unwrap();
    let after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let switch = state.session_switch(&chat).await.unwrap().unwrap();
    assert!((before + 30..=after + 30).contains(&switch.deadline));
}

#[tokio::test]
async fn new_session_stalled_command_is_cancelled_within_thirty_seconds() {
    let mut agent = FakeAgent::new();
    agent.stalled_operation = Some("new");
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(
        Arc::new(agent),
        state.clone(),
        vec![Arc::new(FakeChannel::default())],
    );
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(31),
        engine.handle_inbound(inbound("chat-a", "/new")),
    )
    .await
    .expect("new must stop waiting after thirty seconds")
    .unwrap();
    assert!(state.session_switch(&chat).await.unwrap().is_none());
}

#[tokio::test]
async fn new_session_stalled_attachment_expires_without_committing() {
    let mut agent = FakeAgent::new();
    agent.stalled_operation = Some("attach");
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(
        Arc::new(agent),
        state.clone(),
        vec![Arc::new(FakeChannel::default())],
    );
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/new"))
        .await
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(31),
        engine.handle_agent_event(AgentEvent::SessionReplaced {
            session_id: "thr_a".into(),
            replacement_session_id: "thr_b".into(),
            client_id: "host".into(),
        }),
    )
    .await
    .expect("attachment must respect the switch deadline")
    .unwrap();
    assert!(state.session_switch(&chat).await.unwrap().is_none());
    assert_eq!(
        state.current_session(&chat).await.unwrap(),
        Some(SessionId::new("thr_a"))
    );
}

#[tokio::test]
async fn background_question_requires_attach_before_answering() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/help"))
        .await
        .unwrap();
    let request = user_input_request(
        "queued-question",
        &serde_json::json!([{"id":"approach","header":"Approach","question":"Which approach?","options":[{"label":"Fast","description":"Small change"}]}]),
    );
    let before = channel.sent().len();
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(request.clone()))
        .await
        .unwrap();
    let notice = channel.sent().last().unwrap().1.clone();
    assert_eq!(channel.sent().len(), before + 1);
    assert_eq!(
        notice
            .actions
            .iter()
            .map(|a| a.label.as_str())
            .collect::<Vec<_>>(),
        ["Attach"]
    );
    assert!(notice.body.contains("waiting for your answer"));
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(request.clone()))
        .await
        .unwrap();
    assert_eq!(channel.sent().len(), before + 1);
    click_action(&engine, "attach-question", notice.actions[0].token.clone()).await;
    let question = channel.sent().last().unwrap().1.clone();
    assert!(question.body.contains("Which approach?"));
    assert_eq!(question.actions[0].label, "Fast");
    let before_duplicate = channel.sent().len();
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(request))
        .await
        .unwrap();
    assert_eq!(channel.sent().len(), before_duplicate);
    click_action(
        &engine,
        "answer-question",
        question.actions[0].token.clone(),
    )
    .await;
    assert!(channel.updated().last().unwrap().1.body.contains("Fast"));
    assert_eq!(
        agent.interaction_decisions()[0].rpc_id,
        serde_json::json!("queued-question")
    );
}

#[tokio::test]
async fn externally_resolved_background_question_is_not_shown_after_attach() {
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/help"))
        .await
        .unwrap();
    let request = user_input_request(
        "resolved-question",
        &serde_json::json!([{"id":"q","header":"Question","question":"Choose now?","options":[{"label":"Yes","description":"Continue"}]}]),
    );
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(request))
        .await
        .unwrap();
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .body
            .contains("waiting for your answer")
    );
    engine
        .handle_agent_event(AgentEvent::InteractionResolved {
            session_id: "thr_a".into(),
            request_id: "resolved-question".into(),
        })
        .await
        .unwrap();
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    assert!(
        !channel
            .sent()
            .last()
            .unwrap()
            .1
            .body
            .contains("Choose now?")
    );
}

#[tokio::test]
async fn a_custom_question_answer_requires_the_session_to_remain_attached() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(user_input_request(
            "custom-question",
            &serde_json::json!([{"id":"q","header":"Question","question":"Choose?","options":[]}]),
        )))
        .await
        .unwrap();
    click_action(
        &engine,
        "begin-custom",
        channel.sent().last().unwrap().1.actions[0].token.clone(),
    )
    .await;
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/detach"))
        .await
        .unwrap();
    assert!(
        engine
            .handle_inbound(inbound_as("chat-a", "owner-42", "answer after detach"))
            .await
            .is_err()
    );
    assert!(agent.interaction_decisions().is_empty());
}

#[tokio::test]
async fn restart_preserves_background_recipients_without_bound_turn_views() {
    for detach in [false, true] {
        let directory = tempdir().unwrap();
        let path = directory.path().join("state.sqlite3");
        let agent = Arc::new(FakeAgent::new());
        let channel = Arc::new(FakeChannel::default());
        let state = SqliteState::open(&path).await.unwrap();
        let engine = Engine::new(agent.clone(), state, vec![channel.clone()]);
        engine.restore_bindings_deferred().await.unwrap();
        engine
            .handle_inbound(inbound_as("chat-a", "owner-42", "/help"))
            .await
            .unwrap();
        if detach {
            engine
                .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
                .await
                .unwrap();
            engine
                .handle_inbound(inbound_as("chat-a", "owner-42", "/detach"))
                .await
                .unwrap();
        }
        drop(engine);
        let restarted = Engine::new(
            agent.clone(),
            SqliteState::open(&path).await.unwrap(),
            vec![channel.clone()],
        );
        assert_eq!(restarted.restore_bindings().await.unwrap(), 0);
        let before = channel.sent().len();
        restarted
            .handle_agent_event(AgentEvent::TurnCompleted {
                session_id: "thr_b".into(),
                turn_id: "turn_after_restart".into(),
                status: TurnStatus::Completed,
                error: None,
            })
            .await
            .unwrap();
        settle_background(&restarted).await;
        let sent = channel.sent();
        assert_eq!(sent.len(), before + 1, "detach={detach}");
        assert_eq!(sent.last().unwrap().0.conversation_id, "chat-a");
        click_action(
            &restarted,
            "attach-after-restart",
            sent.last().unwrap().1.actions[0].token.clone(),
        )
        .await;
        assert!(agent.calls().contains(&"attach:thr_b".to_owned()));
    }
}

#[tokio::test]
async fn restored_background_recipients_respect_bot_identity_channels_and_disable_setting() {
    for (identity, enabled, present, expected) in [
        ("bot-a", true, true, 1),
        ("bot-b", true, true, 0),
        ("bot-a", false, true, 0),
        ("bot-a", true, false, 0),
    ] {
        let state = SqliteState::in_memory().await.unwrap();
        let agent = Arc::new(FakeAgent::new());
        let original = Arc::new(FakeChannel {
            bot_identity: Some("bot-a".into()),
            ..FakeChannel::default()
        });
        let engine = Engine::new(agent.clone(), state.clone(), vec![original]);
        engine.restore_bindings_deferred().await.unwrap();
        engine
            .handle_inbound(inbound_as("chat-a", "owner-42", "/help"))
            .await
            .unwrap();
        drop(engine);
        let channel = Arc::new(FakeChannel {
            bot_identity: Some(identity.into()),
            ..FakeChannel::default()
        });
        let channels: Vec<Arc<dyn ChannelAdapter>> = if present {
            vec![channel.clone()]
        } else {
            vec![]
        };
        let restarted =
            Engine::new(agent, state, channels).with_background_turn_notifications(enabled);
        restarted.restore_bindings_deferred().await.unwrap();
        restarted
            .handle_agent_event(AgentEvent::TurnCompleted {
                session_id: "thr_b".into(),
                turn_id: "background".into(),
                status: TurnStatus::Completed,
                error: None,
            })
            .await
            .unwrap();
        settle_background(&restarted).await;
        assert_eq!(
            channel.sent().len(),
            expected,
            "{identity}, enabled={enabled}, present={present}"
        );
    }
}

#[tokio::test]
async fn background_and_history_share_live_process_format_and_visibility() {
    for reasoning in [false, true] {
        for tools in [false, true] {
            let items: Vec<_> = [
                ("u", "userMessage", "Question"),
                ("r", "reasoning", "Consider options"),
                ("t", "commandExecution", "cargo test"),
                ("c", "commentary", "Checking results"),
                ("a", "agentMessage", "Final answer"),
            ]
            .into_iter()
            .map(|(id, kind, text)| ItemSummary {
                id: id.into(),
                kind: kind.into(),
                text: Some(text.into()),
                status: Some("completed".into()),
            })
            .collect();
            let agent = Arc::new(FakeAgent::with_history(vec![TurnSummary {
                id: "process_turn".into(),
                status: TurnStatus::Completed,
                user_text: Some("Question".into()),
                agent_text: Some("Final answer".into()),
                tools: vec![],
                items: items.clone(),
            }]));
            let channel = Arc::new(FakeChannel::default());
            let engine = Engine::new(
                agent,
                SqliteState::in_memory().await.unwrap(),
                vec![channel.clone()],
            )
            .with_output(agentix_core::OutputConfig {
                show_reasoning: reasoning,
                show_tool_calls: tools,
            });
            engine
                .handle_inbound(inbound("chat-a", "/help"))
                .await
                .unwrap();
            engine
                .handle_agent_event(AgentEvent::TurnCompleted {
                    session_id: "thr_a".into(),
                    turn_id: "process_turn".into(),
                    status: TurnStatus::Completed,
                    error: None,
                })
                .await
                .unwrap();
            settle_background(&engine).await;
            let background = channel.sent().last().unwrap().1.clone();
            engine
                .handle_inbound(inbound("chat-a", "/attach thr_a"))
                .await
                .unwrap();
            let attached = channel.sent().last().unwrap().1.clone();
            engine
                .handle_inbound(inbound("chat-a", "/history"))
                .await
                .unwrap();
            let history = channel.sent().last().unwrap().1.clone();
            for item in items {
                engine
                    .handle_agent_event(AgentEvent::ItemCompleted {
                        session_id: "thr_a".into(),
                        turn_id: "live_process".into(),
                        item,
                    })
                    .await
                    .unwrap();
            }
            engine
                .handle_agent_event(AgentEvent::TurnCompleted {
                    session_id: "thr_a".into(),
                    turn_id: "live_process".into(),
                    status: TurnStatus::Completed,
                    error: None,
                })
                .await
                .unwrap();
            settle_background(&engine).await;
            let live = channel.updated().last().unwrap().1.clone();
            for view in [&background, &attached, &history] {
                assert_eq!(view.sections, live.sections);
                assert_eq!(view.body.contains("Consider options"), reasoning);
                assert_eq!(view.body.contains("Checking results"), reasoning);
                assert_eq!(view.body.contains("cargo test"), tools);
                assert_eq!(view.body.matches("Final answer").count(), 1);
                assert!(view.body.contains(&live.body));
            }
        }
    }
}

#[tokio::test]
async fn attaching_running_history_retains_process_items_when_streaming_continues() {
    let agent = Arc::new(FakeAgent::with_history(vec![TurnSummary {
        id: "running_history".into(),
        status: TurnStatus::InProgress,
        user_text: Some("Question".into()),
        agent_text: Some("Progress".into()),
        tools: vec![],
        items: [
            ("r", "reasoning", "Initial thought"),
            ("a", "agentMessage", "Progress"),
            ("t", "commandExecution", "cargo test"),
        ]
        .into_iter()
        .map(|(id, kind, text)| ItemSummary {
            id: id.into(),
            kind: kind.into(),
            text: Some(text.into()),
            status: None,
        })
        .collect(),
    }]));
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent,
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_output(agentix_core::OutputConfig {
        show_reasoning: true,
        show_tool_calls: true,
    });
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let attached = channel.sent().last().unwrap().1.clone();
    assert_eq!(
        attached
            .sections
            .iter()
            .map(|s| s.title.as_str())
            .collect::<Vec<_>>(),
        ["👤 You", "🧠 Reasoning", "🤖 Codex", "🔨 Tool Call"]
    );
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "running_history".into(),
            item_id: "answer".into(),
            delta: "Done".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "running_history".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    let updated = channel.updated().last().unwrap().1.clone();
    assert_eq!(attached.sections[3].expanded, Some(true));
    let mut expected = attached.sections;
    expected[3].expanded = Some(false);
    assert_eq!(&updated.sections[..4], &expected);
    assert_eq!(updated.sections[4].body, "Done");
}

#[tokio::test]
async fn draining_completion_includes_process_items_produced_after_switching() {
    let agent = Arc::new(FakeAgent::with_history(vec![TurnSummary {
        id: "draining_process".into(),
        status: TurnStatus::Completed,
        user_text: Some("Question".into()),
        agent_text: Some("Final answer".into()),
        tools: vec![],
        items: [
            ("r", "reasoning", "Background thought"),
            ("t", "commandExecution", "Background command"),
            ("a", "agentMessage", "Final answer"),
        ]
        .into_iter()
        .map(|(id, kind, text)| ItemSummary {
            id: id.into(),
            kind: kind.into(),
            text: Some(text.into()),
            status: None,
        })
        .collect(),
    }]));
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent,
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_output(agentix_core::OutputConfig {
        show_reasoning: true,
        show_tool_calls: true,
    });
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "draining_process".into(),
        })
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_b"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "draining_process".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    settle_background(&engine).await;
    let view = channel.sent().last().unwrap().1.clone();
    assert_eq!(view.status, agentix_core::ViewStatus::Background);
    assert!(view.body.contains("Background thought"));
    assert!(view.body.contains("Background command"));
    assert!(view.body.contains("Final answer"));
    assert_eq!(view.sections.len(), 4);
}

#[tokio::test]
async fn draining_truncated_history_preserves_received_items_and_updates_matching_ids() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_output(agentix_core::OutputConfig {
        show_reasoning: true,
        show_tool_calls: true,
    });
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "long".into(),
        })
        .await
        .unwrap();
    let item = |n: usize, text: String| ItemSummary {
        id: format!("tool-{n}"),
        kind: "commandExecution".into(),
        text: Some(text),
        status: Some("completed".into()),
    };
    for n in 0..10 {
        engine
            .handle_agent_event(AgentEvent::ItemCompleted {
                session_id: "thr_a".into(),
                turn_id: "long".into(),
                item: item(n, format!("Original {n}")),
            })
            .await
            .unwrap();
    }
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "long".into(),
            item_id: "long:assistant".into(),
            delta: "Partial answer".into(),
        })
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_b"))
        .await
        .unwrap();
    *agent.history_turns.lock().unwrap() = vec![TurnSummary {
        id: "long".into(),
        status: TurnStatus::Completed,
        user_text: Some("Question".into()),
        agent_text: Some("Done".into()),
        tools: vec![],
        items: (5..25).map(|n| item(n, format!("Updated {n}"))).collect(),
    }];
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "long".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    settle_background(&engine).await;
    let view = channel.updated().last().unwrap().1.clone();
    for n in 0..5 {
        assert!(view.body.contains(&format!("Original {n}")));
    }
    for n in 5..25 {
        assert!(view.body.contains(&format!("Updated {n}")));
    }
    assert!(!view.body.contains("Original 5"));
    assert_eq!(view.body.matches("Updated 5").count(), 1);
    assert!(view.body.contains("Done"));
}

#[tokio::test]
async fn history_routes_preserve_all_user_inputs() {
    for command in ["background", "/attach thr_a", "/history"] {
        let agent = Arc::new(FakeAgent::with_history(vec![TurnSummary {
            id: "multi-user".into(),
            status: TurnStatus::Completed,
            user_text: Some("First request\n\nFollow-up request".into()),
            agent_text: Some("Answer".into()),
            tools: vec![],
            items: [("u1", "First request"), ("u2", "Follow-up request")]
                .into_iter()
                .map(|(id, text)| ItemSummary {
                    id: id.into(),
                    kind: "userMessage".into(),
                    text: Some(text.into()),
                    status: None,
                })
                .collect(),
        }]));
        let channel = Arc::new(FakeChannel::default());
        let engine = Engine::new(
            agent,
            SqliteState::in_memory().await.unwrap(),
            vec![channel.clone()],
        );
        if command == "background" {
            engine
                .handle_inbound(inbound("chat-a", "/help"))
                .await
                .unwrap();
            engine
                .handle_agent_event(AgentEvent::TurnCompleted {
                    session_id: "thr_a".into(),
                    turn_id: "multi-user".into(),
                    status: TurnStatus::Completed,
                    error: None,
                })
                .await
                .unwrap();
            settle_background(&engine).await;
        } else {
            engine
                .handle_inbound(inbound("chat-a", "/attach thr_a"))
                .await
                .unwrap();
            if command == "/history" {
                engine
                    .handle_inbound(inbound("chat-a", command))
                    .await
                    .unwrap();
            }
        }
        let view = channel.sent().last().unwrap().1.clone();
        assert_eq!(view.sections[0].body, "First request\n\nFollow-up request");
        assert!(view.body.contains("First request"));
        assert!(view.body.contains("Follow-up request"));
    }
}

#[tokio::test]
async fn background_error_closes_the_previous_process_panel() {
    let agent = Arc::new(FakeAgent::with_history(vec![TurnSummary {
        id: "failed_process".into(),
        status: TurnStatus::Failed,
        user_text: Some("Question".into()),
        agent_text: None,
        tools: vec![],
        items: vec![ItemSummary {
            id: "tool".into(),
            kind: "commandExecution".into(),
            text: Some("Running".into()),
            status: None,
        }],
    }]));
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent,
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_output(agentix_core::OutputConfig {
        show_reasoning: true,
        show_tool_calls: true,
    });
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "failed_process".into(),
            status: TurnStatus::Failed,
            error: Some("Failed to run".into()),
        })
        .await
        .unwrap();
    settle_background(&engine).await;
    let view = channel.sent().last().unwrap().1.clone();
    assert_eq!(view.sections.last().unwrap().title, "Error");
    assert_eq!(view.sections[1].expanded, Some(false));
}

fn last_turn_fixture(status: TurnStatus) -> TurnSummary {
    TurnSummary {
        id: "turn_last".into(),
        status,
        user_text: Some("Investigate the failing build".into()),
        agent_text: Some("Checking the compiler output".into()),
        tools: Vec::new(),
        items: vec![
            ItemSummary {
                id: "reason".into(),
                kind: "reasoning".into(),
                text: Some("Trace the first failure".into()),
                status: None,
            },
            ItemSummary {
                id: "tool".into(),
                kind: "commandExecution".into(),
                text: Some("cargo check".into()),
                status: Some("completed".into()),
            },
        ],
    }
}

fn last_turn_delta(delta: &str) -> AgentEvent {
    AgentEvent::AgentMessageDelta {
        session_id: "thr_a".into(),
        turn_id: "turn_last".into(),
        item_id: "fresh".into(),
        delta: delta.into(),
    }
}

#[tokio::test]
async fn last_reposts_live_card_with_process_content_and_moves_stop_and_updates() {
    let agent = Arc::new(FakeAgent::with_history(vec![last_turn_fixture(
        TurnStatus::InProgress,
    )]));
    let channel = Arc::new(FakeChannel {
        streaming_interval: Some(std::time::Duration::ZERO),
        ..FakeChannel::default()
    });
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_output(agentix_core::OutputConfig {
        show_reasoning: true,
        show_tool_calls: true,
    });
    let chat = ConversationRef::new(ChannelKind::Telegram, "chat-last");
    engine
        .handle_inbound(InboundEnvelope::text(
            "attach-last",
            chat.clone(),
            "owner",
            "/attach thr_a",
        ))
        .await
        .unwrap();
    engine
        .handle_agent_event(last_turn_delta("Unsaved live output"))
        .await
        .unwrap();
    let original = channel.sent().last().unwrap().1.clone();
    let old_message = visible_stop_messages(&channel)[0].clone();
    let old_token = original.actions[0].token.clone();
    let count = channel.messages.lock().unwrap().len();
    engine
        .handle_inbound(InboundEnvelope::text(
            "last-live",
            chat.clone(),
            "owner",
            "/last",
        ))
        .await
        .unwrap();
    assert_eq!(channel.messages.lock().unwrap().len(), count + 1);
    let repost = channel.sent().last().unwrap().1.clone();
    assert!(original.body.contains("Trace the first failure"));
    assert!(original.body.contains("cargo check"));
    assert_eq!(repost.body, original.body);
    assert_eq!(repost.sections, original.sections);
    assert_eq!(repost.status, original.status);
    assert_eq!(repost.actions.len(), 1);
    assert_eq!(repost.actions[0].label, "Stop");
    assert_ne!(repost.actions[0].token, old_token);
    let new_message = visible_stop_messages(&channel);
    assert_eq!(new_message.len(), 1);
    assert_ne!(new_message[0], old_message);
    assert!(
        engine
            .handle_inbound(InboundEnvelope::action(
                "stale-last-stop",
                chat.clone(),
                "owner",
                old_token
            ))
            .await
            .is_err()
    );
    engine
        .handle_agent_event(last_turn_delta(" continues"))
        .await
        .unwrap();
    assert_eq!(channel.updated().last().unwrap().0, new_message[0]);
    let token = channel.updated().last().unwrap().1.actions[0].token.clone();
    engine
        .handle_inbound(InboundEnvelope::action("last-stop", chat, "owner", token))
        .await
        .unwrap();
    assert!(agent.calls().contains(&"stop:thr_a:turn_last".to_string()));
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_last".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    assert_eq!(channel.updated().last().unwrap().0, new_message[0]);
    assert!(visible_stop_messages(&channel).is_empty());
}

#[tokio::test]
async fn last_restores_completed_card_from_cold_output_without_losing_reasoning() {
    let agent = Arc::new(FakeAgent::with_history(vec![last_turn_fixture(
        TurnStatus::InProgress,
    )]));
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_output(agentix_core::OutputConfig {
        show_reasoning: true,
        show_tool_calls: true,
    });
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_last".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    let completed = channel.sent().last().unwrap().1.clone();
    {
        let mut turns = agent.history_turns.lock().unwrap();
        turns[0].status = TurnStatus::Completed;
        turns[0].items.clear();
    }
    engine
        .handle_inbound(inbound("chat-a", "/last"))
        .await
        .unwrap();
    let repost = channel.sent().last().unwrap().1.clone();
    assert_eq!(repost.body, completed.body);
    assert_eq!(repost.sections, completed.sections);
    assert!(repost.actions.is_empty());
}

#[tokio::test]
async fn last_reads_only_latest_history_preserves_cursor_and_supports_read_only() {
    for read_only in [false, true] {
        let mut agent = FakeAgent::with_history(vec![last_turn_fixture(TurnStatus::Completed)]);
        agent.read_only = read_only;
        let agent = Arc::new(agent);
        let channel = Arc::new(FakeChannel::default());
        let engine = Engine::new(
            agent.clone(),
            SqliteState::in_memory().await.unwrap(),
            vec![channel.clone()],
        )
        .with_output(agentix_core::OutputConfig {
            show_reasoning: true,
            show_tool_calls: true,
        });
        engine
            .handle_inbound(inbound("chat-a", "/attach thr_a"))
            .await
            .unwrap();
        assert!(
            channel
                .synced_menus
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .commands
                .iter()
                .any(|c| c.name == "last" && c.contextual)
        );
        engine
            .handle_inbound(inbound("chat-a", "/help"))
            .await
            .unwrap();
        assert!(channel.sent().last().unwrap().1.body.contains("**/last**"));
        *agent.history_result_cursors.lock().unwrap() = (Some("must-not-replace".into()), None);
        let count = channel.messages.lock().unwrap().len();
        engine
            .handle_inbound(inbound("chat-a", "/last"))
            .await
            .unwrap();
        assert_eq!(channel.messages.lock().unwrap().len(), count + 1);
        let view = channel.sent().last().unwrap().1.clone();
        assert!(view.body.contains("Trace the first failure"));
        assert!(view.body.contains("Checking the compiler output"));
        assert!(view.actions.is_empty());
        assert_eq!(agent.calls().last().unwrap(), "history:thr_a:1");
        engine
            .handle_inbound(inbound("chat-a", "/history older"))
            .await
            .unwrap();
        assert_eq!(
            agent.history_cursors().last().unwrap(),
            &Some("older".into())
        );
    }
}

#[tokio::test]
async fn last_requires_attachment_and_handles_empty_history() {
    let agent = Arc::new(FakeAgent::with_history(Vec::new()));
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent,
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_output(agentix_core::OutputConfig {
        show_reasoning: true,
        show_tool_calls: true,
    });
    assert!(matches!(
        engine.handle_inbound(inbound("chat-a", "/last")).await,
        Err(EngineError::NoCurrentSession)
    ));
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/last"))
        .await
        .unwrap();
    assert_eq!(
        channel.sent().last().unwrap().1.body,
        "No conversation history yet."
    );
}

#[tokio::test]
async fn last_refreshes_read_only_running_history_and_follows_its_completion() {
    let mut agent = FakeAgent::with_history(vec![last_turn_fixture(TurnStatus::InProgress)]);
    agent.read_only = true;
    let agent = Arc::new(agent);
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    )
    .with_output(agentix_core::OutputConfig {
        show_reasoning: true,
        show_tool_calls: true,
    });
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    for (request, status) in [TurnStatus::InProgress, TurnStatus::Completed]
        .into_iter()
        .enumerate()
    {
        {
            let mut turns = agent.history_turns.lock().unwrap();
            turns[0].agent_text = Some("Newly saved output".into());
            turns[0].status = status.clone();
        }
        engine
            .handle_inbound(InboundEnvelope::text(
                format!("last-{request}"),
                ConversationRef::new(ChannelKind::Telegram, "chat-a"),
                "owner",
                "/last",
            ))
            .await
            .unwrap();
        let view = channel.sent().last().unwrap().1.clone();
        assert!(view.body.contains("Newly saved output"));
        assert!(view.body.contains("Trace the first failure"));
        assert!(view.actions.is_empty());
        assert_eq!(
            view.status,
            if status == TurnStatus::Completed {
                agentix_core::ViewStatus::Success
            } else {
                agentix_core::ViewStatus::Running
            }
        );
    }
}

#[tokio::test]
async fn last_hydrates_new_running_history_and_reposts_repeatedly() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    *agent.history_turns.lock().unwrap() = vec![last_turn_fixture(TurnStatus::InProgress)];
    let mut previous = None;
    for request in 0..3 {
        let count = channel.messages.lock().unwrap().len();
        engine
            .handle_inbound(InboundEnvelope::text(
                format!("last-{request}"),
                ConversationRef::new(ChannelKind::Telegram, "chat-a"),
                "owner",
                "/last",
            ))
            .await
            .unwrap();
        assert_eq!(channel.messages.lock().unwrap().len(), count + 1);
        let messages = visible_stop_messages(&channel);
        assert_eq!(messages.len(), 1);
        assert_ne!(previous.as_ref(), Some(&messages[0]));
        previous = Some(messages[0].clone());
    }
    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    assert!(visible_stop_messages(&channel).is_empty());
}

#[tokio::test]
async fn last_uses_attached_session_despite_background_output() {
    let agent = Arc::new(FakeAgent::with_history(vec![last_turn_fixture(
        TurnStatus::InProgress,
    )]));
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent,
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_b".into(),
            turn_id: "turn_background".into(),
            item_id: "background".into(),
            delta: "Unrelated output".into(),
        })
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/last"))
        .await
        .unwrap();
    let view = channel.sent().last().unwrap().1.clone();
    assert!(view.body.contains("Checking the compiler output"));
    assert!(!view.body.contains("Unrelated output"));
    assert_eq!(view.actions[0].label, "Stop");
}

#[tokio::test]
async fn exit_notice_precedes_slow_turn_card_cleanup() {
    let agent = Arc::new(FakeAgent::with_history(vec![last_turn_fixture(
        TurnStatus::InProgress,
    )]));
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent,
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    *channel.require_exit_notice_before_update.lock().unwrap() = true;
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
}
#[tokio::test]
async fn exit_cleanup_does_not_wait_indefinitely_for_card_updates() {
    let agent = Arc::new(FakeAgent::with_history(vec![last_turn_fixture(
        TurnStatus::InProgress,
    )]));
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent,
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    *channel.stall_updates.lock().unwrap() = true;
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        engine.handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        }),
    )
    .await
    .expect("card cleanup must not block subsequent lifecycle events")
    .unwrap();
}

#[tokio::test]
async fn attach_does_not_wait_for_optional_session_title() {
    let mut agent = FakeAgent::new();
    agent.stalled_operation = Some("list");
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(Arc::new(agent), state.clone(), vec![channel]);
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        engine.handle_inbound(inbound("chat-a", "/attach thr_a")),
    )
    .await
    .expect("optional title lookup must not delay attachment")
    .unwrap();
    assert_eq!(
        state
            .current_session(&ConversationRef::new(ChannelKind::Telegram, "chat-a"))
            .await
            .unwrap(),
        Some(SessionId::new("thr_a"))
    );
}

#[tokio::test]
async fn attach_delivers_history_while_optional_title_lookup_is_pending() {
    let mut adapter = FakeAgent::new();
    adapter.stalled_operation = Some("list");
    let agent = Arc::new(adapter);
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        engine.handle_inbound(inbound("chat-a", "/attach thr_a")),
    )
    .await
    .expect("optional title lookup must not delay attachment feedback")
    .unwrap();
    assert!(
        agent
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|call| call == "history:thr_a:1"),
        "optional title lookup must not delay starting history recovery"
    );
    assert!(
        channel
            .sent()
            .iter()
            .any(|(_, view)| view.body.contains("previous answer"))
    );
}

#[tokio::test]
async fn session_switch_continues_when_old_stop_card_edit_stalls() {
    assert_operation_continues_with_stalled_stop_card(false).await;
}

#[tokio::test]
async fn detach_continues_when_old_stop_card_edit_stalls() {
    assert_operation_continues_with_stalled_stop_card(true).await;
}

async fn assert_operation_continues_with_stalled_stop_card(detach: bool) {
    let agent = Arc::new(FakeAgent::with_history(vec![last_turn_fixture(
        TurnStatus::InProgress,
    )]));
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let old_token = channel.sent().last().unwrap().1.actions[0].token.clone();
    *agent.history_turns.lock().unwrap() = Vec::new();
    *channel.stall_updates.lock().unwrap() = true;
    tokio::time::timeout(
        std::time::Duration::from_millis(500),
        engine.handle_inbound(inbound(
            "chat-a",
            if detach { "/detach" } else { "/attach thr_b" },
        )),
    )
    .await
    .expect("editing a revoked Stop button must not stall session navigation")
    .unwrap();
    let current = state
        .current_session(&ConversationRef::new(ChannelKind::Telegram, "chat-a"))
        .await
        .unwrap();
    assert_eq!(
        current,
        if detach {
            None
        } else {
            Some(SessionId::new("thr_b"))
        }
    );
    assert!(matches!(
        engine
            .handle_inbound(InboundEnvelope::action(
                "stale-navigation-stop",
                ConversationRef::new(ChannelKind::Telegram, "chat-a"),
                "owner",
                old_token,
            ))
            .await,
        Err(EngineError::InvalidAction)
    ));
    assert!(!agent.calls().iter().any(|call| call.starts_with("stop:")));
    if !detach {
        engine
            .handle_inbound(inbound("chat-a", "Continue immediately"))
            .await
            .unwrap();
        assert!(
            channel
                .sent()
                .iter()
                .any(|(_, view)| view.body.contains("Continue immediately"))
        );
    }
}

#[tokio::test]
async fn slow_prompt_confirmation_reuses_the_pending_input_card() {
    Box::pin(assert_slow_prompt_feedback(None)).await;
}

#[tokio::test]
async fn slow_prompt_failure_finalizes_the_pending_input_card() {
    Box::pin(assert_slow_prompt_feedback(Some(false))).await;
}

#[tokio::test]
async fn slow_prompt_uncertainty_finalizes_without_resending() {
    Box::pin(assert_slow_prompt_feedback(Some(true))).await;
}

async fn assert_slow_prompt_feedback(failure: Option<bool>) {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut adapter = FakeAgent::new();
    adapter.start_gate = Some(gate.clone());
    if failure == Some(true) {
        adapter.uncertain_start = Some("Acknowledgement lost".into());
    } else if failure == Some(false) {
        *adapter.start_failures.lock().unwrap() = 1;
    }
    let agent = Arc::new(adapter);
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let before = channel.messages.lock().unwrap().len();
    let pending = engine.handle_inbound(inbound("chat-a", "Explain the slow request"));
    tokio::pin!(pending);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(250), &mut pending)
            .await
            .is_err()
    );
    assert_eq!(
        channel.messages.lock().unwrap().len(),
        before + 1,
        "show input while waiting for acknowledgement"
    );
    let (_, view) = channel.sent().last().unwrap().clone();
    let message = channel
        .messages
        .lock()
        .unwrap()
        .iter()
        .find(|(_, view)| view.body.contains("Explain the slow request"))
        .unwrap()
        .0
        .clone();
    assert!(view.body.contains("Explain the slow request"));
    assert_eq!(view.status, agentix_core::ViewStatus::Waiting);
    assert!(view.actions.is_empty(), "turn ID is not known yet");
    gate.notify_one();
    let result = tokio::time::timeout(std::time::Duration::from_secs(1), pending)
        .await
        .unwrap();
    assert_eq!(result.is_err(), failure.is_some());
    assert_eq!(
        channel.messages.lock().unwrap().len(),
        before + 1,
        "continue in the same card"
    );
    let (updated, view) = channel.updated().last().unwrap().clone();
    assert_eq!(updated, message);
    assert!(view.body.contains("Explain the slow request"));
    assert_eq!(
        view.status,
        match failure {
            None => agentix_core::ViewStatus::Running,
            Some(false) => agentix_core::ViewStatus::Error,
            Some(true) => agentix_core::ViewStatus::Warning,
        }
    );
    assert_eq!(view.actions.len(), usize::from(failure.is_none()));
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.starts_with("start:"))
            .count(),
        1
    );
}

#[tokio::test]
async fn first_background_notification_loads_title_without_attach() {
    use agentix_core::{AgentKind, AgentRegistry};

    for registry in [false, true] {
        let gate = Arc::new(tokio::sync::Notify::new());
        let mut fake = FakeAgent::new();
        fake.title_gate = Some(gate.clone());
        let adapter = Arc::new(fake);
        let agent: Arc<dyn AgentAdapter> = if registry {
            Arc::new(AgentRegistry::new(vec![(AgentKind::Codex, adapter.clone())]).unwrap())
        } else {
            adapter.clone()
        };
        let channel = Arc::new(FakeChannel::default());
        let engine = Engine::new(
            agent,
            SqliteState::in_memory().await.unwrap(),
            vec![channel.clone()],
        );
        engine
            .handle_inbound(inbound("chat-a", "/help"))
            .await
            .unwrap();
        let completion = engine.handle_agent_event(AgentEvent::TurnCompleted {
            session_id: if registry { "codex:thr_a" } else { "thr_a" }.into(),
            turn_id: "turn-previous".into(),
            status: TurnStatus::Completed,
            error: None,
        });
        let release_title = async {
            while !adapter.calls().iter().any(|call| call == "title_read") {
                tokio::task::yield_now().await;
            }
            gate.notify_one();
        };
        let (result, ()) = tokio::join!(completion, release_title);
        result.unwrap();
        settle_background(&engine).await;
        let view = channel.sent().last().unwrap().1.clone();
        assert_eq!(view.status, agentix_core::ViewStatus::Background);
        assert_eq!(view.title, "Codex · thr_a · Parser cleanup");
        assert!(
            !adapter
                .calls()
                .iter()
                .any(|call| call.starts_with("attach:"))
        );
    }
}

#[tokio::test]
async fn background_feedback_does_not_wait_for_optional_title() {
    let mut agent = FakeAgent::new();
    agent.stalled_operation = Some("list");
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(agent),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_millis(100),
        engine.handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn-previous".into(),
            status: TurnStatus::Completed,
            error: None,
        }),
    )
    .await
    .expect("background completion must not wait for title metadata")
    .unwrap();
    settle_background(&engine).await;
    assert_eq!(
        channel.sent().last().unwrap().1.status,
        agentix_core::ViewStatus::Background
    );
    assert_eq!(channel.sent().last().unwrap().1.title, "Codex · thr_a");
}

#[tokio::test]
async fn background_title_timeout_preserves_reader_and_native_identity() {
    use agentix_core::{AgentKind, AgentRegistry};

    let gate = Arc::new(tokio::sync::Notify::new());
    let mut fake = FakeAgent::new();
    fake.title_gate = Some(gate.clone());
    let adapter = Arc::new(fake);
    let registry = AgentRegistry::new(vec![(AgentKind::Codex, adapter.clone())]).unwrap();
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(registry),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    for turn in ["first", "second"] {
        engine
            .handle_agent_event(AgentEvent::TurnCompleted {
                session_id: "codex:thr_a".into(),
                turn_id: turn.into(),
                status: TurnStatus::Completed,
                error: None,
            })
            .await
            .unwrap();
        settle_background(&engine).await;
        let title = channel.sent().last().unwrap().1.title.clone();
        if turn == "first" {
            assert_eq!(title, "Codex · thr_a");
            gate.notify_one();
        } else {
            assert!(title.contains("Parser cleanup"), "{title}");
        }
    }
    assert_eq!(
        adapter
            .calls()
            .iter()
            .filter(|call| *call == "title_read")
            .count(),
        1
    );
}

#[tokio::test]
async fn delayed_title_read_is_shared_and_cached_after_attach() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut adapter = FakeAgent::new();
    adapter.title_gate = Some(gate.clone());
    let agent = Arc::new(adapter);
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-b", "/attach thr_b"))
        .await
        .unwrap();
    assert_eq!(
        agent
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| *call == "title_read")
            .count(),
        1
    );
    gate.notify_one();
    tokio::time::timeout(std::time::Duration::from_millis(200), async {
        loop {
            tokio::task::yield_now().await;
            engine
                .handle_inbound(inbound("chat-a", "/current"))
                .await
                .unwrap();
            if channel
                .sent()
                .last()
                .unwrap()
                .1
                .title
                .contains("Parser cleanup")
            {
                break;
            }
        }
    })
    .await
    .expect("completed metadata must populate the shared cache");
}

#[tokio::test]
async fn dropping_engine_cancels_pending_title_read() {
    let mut adapter = FakeAgent::new();
    adapter.title_gate = Some(Arc::new(tokio::sync::Notify::new()));
    let agent = Arc::new(adapter);
    let weak = Arc::downgrade(&agent);
    let engine = Engine::new(
        agent,
        SqliteState::in_memory().await.unwrap(),
        vec![Arc::new(FakeChannel::default())],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    drop(engine);
    tokio::time::timeout(std::time::Duration::from_millis(100), async {
        while weak.upgrade().is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("metadata reader must not outlive its engine owner");
}

async fn pending_runtime_input() -> (
    Engine,
    Arc<FakeAgent>,
    Arc<FakeChannel>,
    Arc<tokio::sync::Notify>,
    SqliteState,
) {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut adapter = FakeAgent::new();
    adapter.start_gate = Some(gate.clone());
    let agent = Arc::new(adapter);
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    // The unreleased gate proves acknowledgement cannot complete. This timeout
    // only detects a blocked runtime lane, allowing for CI database/scheduler load.
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        engine.execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "pending runtime input",
        ))),
    )
    .await
    .expect("release the runtime lane before input acknowledgement")
    .unwrap();
    assert!(
        agent
            .calls()
            .iter()
            .any(|call| call == "start:thr_a:pending runtime input"),
        "the input must reach the blocked adapter before the runtime lane is released"
    );
    (engine, agent, channel, gate, state)
}

async fn apply_next_pending_input(engine: &Engine) {
    let work = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        engine.next_pending_prompt(),
    )
    .await
    .unwrap();
    engine.execute_work(work).await.unwrap();
}

#[tokio::test]
async fn runtime_pending_input_stops_when_early_turn_id_arrives() {
    let (engine, agent, _, gate, _) = pending_runtime_input().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a", "/stop",
        )))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
        })
        .await
        .unwrap();
    let stopped_before_ack = agent
        .calls()
        .iter()
        .any(|call| call == "stop:thr_a:turn_new");
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    assert!(
        stopped_before_ack,
        "use the early turn ID without waiting for turn/start acknowledgement"
    );
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.as_str() == "stop:thr_a:turn_new")
            .count(),
        1
    );
}

#[tokio::test]
async fn runtime_pending_ack_preserves_completed_output_and_card() {
    let (engine, _, channel, gate, _) = pending_runtime_input().await;
    let count = channel.messages.lock().unwrap().len();
    let original_messages = channel
        .messages
        .lock()
        .unwrap()
        .keys()
        .cloned()
        .collect::<HashSet<_>>();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            item_id: "answer".into(),
            delta: "early streamed answer".into(),
        })
        .await
        .unwrap();
    assert!(
        channel
            .updated()
            .iter()
            .any(|(_, view)| view.body.contains("early streamed answer"))
    );
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    assert!(
        engine.working_turns().await.is_empty(),
        "a late acknowledgement must not restart a completed turn"
    );
    assert_eq!(
        channel.messages.lock().unwrap().len(),
        count,
        "complete the existing card and preserve it across the late acknowledgement"
    );
    assert_eq!(
        channel
            .messages
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect::<HashSet<_>>(),
        original_messages
    );
    let views = channel.sent();
    let view = &views.last().unwrap().1;
    assert!(view.body.contains("early streamed answer"));
    assert!(view.actions.is_empty());
}

#[tokio::test]
async fn runtime_pending_queue_preserves_order_and_deduplicates_input() {
    let (engine, agent, _, gate, _) = pending_runtime_input().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "pending runtime input",
        )))
        .await
        .unwrap();
    for text in ["second input", "third input"] {
        engine
            .execute_work(agentix_core::EngineWork::Inbound(inbound("chat-a", text)))
            .await
            .unwrap();
    }
    gate.notify_one();
    for _ in 0..3 {
        apply_next_pending_input(&engine).await;
    }
    let inputs = agent
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("start:") || call.starts_with("steer:"))
        .collect::<Vec<_>>();
    assert_eq!(
        inputs,
        [
            "start:thr_a:pending runtime input",
            "steer:thr_a:turn_new:second input",
            "steer:thr_a:turn_new:third input"
        ]
    );
}

#[tokio::test]
async fn runtime_pending_queue_is_not_retargeted_after_switching() {
    let (engine, agent, channel, gate, _) = pending_runtime_input().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "queued for old session",
        )))
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "/attach thr_b",
        )))
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.starts_with("start:") || call.starts_with("steer:"))
            .count(),
        1
    );
    assert!(engine.working_turns().await.is_empty());
    wait_for_pending_feedback(&channel, "Input not sent", "queued for old session", 1).await;
}

#[tokio::test]
async fn runtime_pending_shutdown_fences_unacknowledged_input() {
    let (engine, agent, _, _, state) = pending_runtime_input().await;
    engine.cancel_pending_prompts().await.unwrap();
    assert_eq!(state.uncertain_event_count().await.unwrap(), 1);
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "pending runtime input",
        )))
        .await
        .unwrap();
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.starts_with("start:"))
            .count(),
        1
    );
}

#[tokio::test]
async fn runtime_pending_stop_survives_detach_before_ack() {
    let (engine, agent, _, gate, _) = pending_runtime_input().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a", "/stop",
        )))
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a", "/detach",
        )))
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    assert!(
        agent
            .calls()
            .iter()
            .any(|call| call == "stop:thr_a:turn_new")
    );
    assert!(engine.working_turns().await.is_empty());
}

#[tokio::test]
async fn runtime_pending_render_failure_retains_queued_input() {
    let (engine, agent, channel, gate, _) = pending_runtime_input().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "queued despite IM failure",
        )))
        .await
        .unwrap();
    *channel.next_update_failures.lock().unwrap() = 1;
    gate.notify_one();
    let work = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        engine.next_pending_prompt(),
    )
    .await
    .unwrap();
    let _ = engine.execute_work(work).await;
    apply_next_pending_input(&engine).await;
    assert!(
        agent
            .calls()
            .iter()
            .any(|call| call == "steer:thr_a:turn_new:queued despite IM failure")
    );
}

#[tokio::test]
async fn runtime_pending_new_input_cannot_overtake_admitted_followup() {
    let (engine, agent, _, gate, _) = pending_runtime_input().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "older followup",
        )))
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    let older = engine.next_pending_prompt().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "newer followup",
        )))
        .await
        .unwrap();
    engine.execute_work(older).await.unwrap();
    apply_next_pending_input(&engine).await;
    let inputs = agent
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("steer:"))
        .collect::<Vec<_>>();
    assert_eq!(
        inputs,
        [
            "steer:thr_a:turn_new:older followup",
            "steer:thr_a:turn_new:newer followup"
        ]
    );
}

#[tokio::test]
async fn runtime_pending_shutdown_retains_admitted_followup_ownership() {
    let (engine, _, _, gate, state) = pending_runtime_input().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "admitted followup",
        )))
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    let _admitted = engine.next_pending_prompt().await;
    engine.cancel_pending_prompts().await.unwrap();
    assert_eq!(
        state.uncertain_event_count().await.unwrap(),
        1,
        "queued completion work remains owned after admission"
    );
}

#[tokio::test]
async fn runtime_pending_stop_cancels_admitted_followup() {
    let (engine, agent, _, gate, _) = pending_runtime_input().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "followup before stop",
        )))
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    let admitted = engine.next_pending_prompt().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a", "/stop",
        )))
        .await
        .unwrap();
    engine.execute_work(admitted).await.unwrap();
    assert!(
        !agent.calls().iter().any(|call| call.starts_with("steer:")),
        "Stop cancels follow-ups even after runtime admission"
    );
}

#[tokio::test]
async fn runtime_pending_detached_early_turn_does_not_strand_sending_card() {
    let (engine, _, channel, gate, _) = pending_runtime_input().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a", "/detach",
        )))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
        })
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    assert!(
        channel
            .updated()
            .iter()
            .any(|(_, view)| view.body.contains("pending runtime input")
                && view.title.contains("Sent")
                && view.actions.is_empty()),
        "finalize the original input card after detaching"
    );
}

#[tokio::test]
async fn runtime_pending_delta_without_start_reuses_input_card() {
    let (engine, _, channel, gate, _) = pending_runtime_input().await;
    let count = channel.messages.lock().unwrap().len();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            item_id: "answer".into(),
            delta: "answer before start event".into(),
        })
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    assert_eq!(
        channel.messages.lock().unwrap().len(),
        count,
        "an early delta must update the pending card without a separate TurnStarted event"
    );
    assert!(
        channel
            .updated()
            .last()
            .unwrap()
            .1
            .body
            .contains("answer before start event")
    );
}

#[tokio::test]
async fn runtime_pending_new_and_exit_keep_distinct_transitions() {
    // The unreleased input gate detects blocking; allow for database and scheduler load.
    for replacement in [false, true] {
        let (engine, _, channel, gate, state) = pending_runtime_input().await;
        let chat = ConversationRef::new(ChannelKind::Telegram, "chat-a");
        if replacement {
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                engine.execute_work(agentix_core::EngineWork::Inbound(inbound("chat-a", "/new"))),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(state.session_switch(&chat).await.unwrap().is_some());
        }
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            engine.execute_work(agentix_core::EngineWork::Event(AgentEvent::SessionExited {
                session_id: "thr_a".into(),
            })),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            channel
                .sent()
                .iter()
                .any(|(_, view)| view.body.contains("Waiting for the new session")),
            replacement
        );
        if replacement {
            engine
                .execute_work(agentix_core::EngineWork::Event(
                    AgentEvent::SessionReplaced {
                        session_id: "thr_a".into(),
                        replacement_session_id: "thr_b".into(),
                        client_id: "host".into(),
                    },
                ))
                .await
                .unwrap();
            assert_eq!(
                state.current_session(&chat).await.unwrap(),
                Some(SessionId::new("thr_b"))
            );
        } else {
            assert!(
                channel
                    .sent()
                    .iter()
                    .any(|(_, view)| view.body.contains("detached automatically"))
            );
        }
        gate.notify_one();
        apply_next_pending_input(&engine).await;
        assert!(
            engine.working_turns().await.is_empty(),
            "late confirmation must not revive the exited session"
        );
    }
}

#[tokio::test]
async fn runtime_pending_stop_uses_delta_turn_id_and_button_cancels_followups() {
    for button in [false, true] {
        let (engine, agent, channel, gate, _) = pending_runtime_input().await;
        if button {
            engine
                .handle_agent_event(AgentEvent::TurnStarted {
                    session_id: "thr_a".into(),
                    turn_id: "turn_new".into(),
                })
                .await
                .unwrap();
        }
        engine
            .handle_agent_event(AgentEvent::AgentMessageDelta {
                session_id: "thr_a".into(),
                turn_id: "turn_new".into(),
                item_id: "answer".into(),
                delta: "early output before stop".into(),
            })
            .await
            .unwrap();
        engine
            .execute_work(agentix_core::EngineWork::Inbound(inbound(
                "chat-a",
                "cancel this followup",
            )))
            .await
            .unwrap();
        let stop = if button {
            let token = channel
                .updated()
                .into_iter()
                .flat_map(|(_, view)| view.actions)
                .find(|action| action.label == "Stop")
                .unwrap()
                .token;
            InboundEnvelope::action(
                "stop-early-card",
                ConversationRef::new(ChannelKind::Telegram, "chat-a"),
                "owner",
                token,
            )
        } else {
            inbound("chat-a", "/stop")
        };
        engine
            .execute_work(agentix_core::EngineWork::Inbound(stop))
            .await
            .unwrap();
        let stopped_before_ack = agent
            .calls()
            .iter()
            .any(|call| call == "stop:thr_a:turn_new");
        gate.notify_one();
        apply_next_pending_input(&engine).await;
        assert!(
            stopped_before_ack,
            "stop immediately when the turn ID is already known"
        );
        wait_for_pending_feedback(&channel, "Input not sent", "cancel this followup", 1).await;
        assert_eq!(
            agent
                .calls()
                .iter()
                .filter(|call| call.as_str() == "stop:thr_a:turn_new")
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn runtime_pending_stop_does_not_interrupt_an_early_completed_turn() {
    let (engine, agent, _, gate, _) = pending_runtime_input().await;
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a", "/stop",
        )))
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    assert!(
        !agent.calls().iter().any(|call| call.starts_with("stop:")),
        "the completed turn must stay completed while its acknowledgement is pending"
    );
}

#[tokio::test]
async fn runtime_pending_generation_is_captured_before_feedback_deadline() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut adapter = FakeAgent::new();
    adapter.start_gate = Some(gate.clone());
    let agent = Arc::new(adapter);
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let request = engine.execute_work(agentix_core::EngineWork::Inbound(inbound(
        "chat-a",
        "input before reconnect",
    )));
    tokio::pin!(request);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), &mut request)
            .await
            .is_err()
    );
    assert!(
        agent
            .calls()
            .iter()
            .any(|call| call == "start:thr_a:input before reconnect")
    );
    agent
        .generation
        .store(2, std::sync::atomic::Ordering::Release);
    tokio::time::timeout(std::time::Duration::from_millis(250), request)
        .await
        .unwrap()
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    assert!(
        engine.working_turns().await.is_empty(),
        "an acknowledgement from before reconnect must not update the new generation"
    );
}

#[tokio::test]
async fn runtime_pending_stop_render_failure_does_not_strand_cancelled_inputs() {
    let (engine, _, channel, gate, _) = pending_runtime_input().await;
    for text in ["cancelled first", "cancelled second"] {
        engine
            .execute_work(agentix_core::EngineWork::Inbound(inbound("chat-a", text)))
            .await
            .unwrap();
    }
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a", "/stop",
        )))
        .await
        .unwrap();
    *channel.next_update_failures.lock().unwrap() = 1;
    gate.notify_one();
    let work = engine.next_pending_prompt().await;
    let _ = engine.execute_work(work).await;
    wait_for_pending_feedback(&channel, "Input not sent", "cancelled", 2).await;
}

#[tokio::test]
async fn runtime_pending_followups_keep_order_when_next_start_is_also_slow() {
    let (engine, agent, _, gate, _) = pending_runtime_input().await;
    for text in ["older next start", "older queued followup"] {
        engine
            .execute_work(agentix_core::EngineWork::Inbound(inbound("chat-a", text)))
            .await
            .unwrap();
    }
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    let next_start = engine.next_pending_prompt().await;
    let older_followup = engine.next_pending_prompt().await;
    engine.execute_work(next_start).await.unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "newer queued followup",
        )))
        .await
        .unwrap();
    engine.execute_work(older_followup).await.unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    apply_next_pending_input(&engine).await;
    engine.cancel_pending_prompts().await.unwrap();
    let inputs = agent
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("start:") || call.starts_with("steer:"))
        .collect::<Vec<_>>();
    assert!(
        inputs.last().unwrap().ends_with(":older queued followup"),
        "earlier accepted input must remain first across a second deferred start: {inputs:?}"
    );
}

#[tokio::test]
async fn runtime_pending_card_delivery_releases_session_dispatch() {
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    let gate = Arc::new(tokio::sync::Notify::new());
    let mut adapter = FakeAgent::new();
    adapter.start_gate = Some(gate.clone());
    let agent = Arc::new(adapter);
    let channel = Arc::new(FakeChannel::default());
    let engine = Arc::new(Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    ));
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    *channel.next_send_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    let mut input = tokio::spawn({
        let engine = engine.clone();
        async move {
            engine
                .execute_work(agentix_core::EngineWork::Inbound(inbound(
                    "chat-a",
                    "pending card input",
                )))
                .await
        }
    });
    tokio::time::timeout(Duration::from_secs(1), entered.cancelled())
        .await
        .unwrap();
    let released = tokio::time::timeout(Duration::from_millis(250), &mut input).await;
    // Always release both gates, including on the failing implementation.
    release.cancel();
    gate.notify_one();
    let dispatched = if let Ok(result) = released {
        result.unwrap().unwrap();
        true
    } else {
        input.await.unwrap().unwrap();
        false
    };
    engine.cancel_pending_prompts().await.unwrap();
    assert!(
        dispatched,
        "a slow Sending card must not retain session dispatch"
    );
}

async fn slow_pending_card() -> (
    Engine,
    Arc<FakeAgent>,
    Arc<FakeChannel>,
    Arc<tokio::sync::Notify>,
    tokio_util::sync::CancellationToken,
) {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut adapter = FakeAgent::new();
    adapter.start_gate = Some(gate.clone());
    let agent = Arc::new(adapter);
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let release = tokio_util::sync::CancellationToken::new();
    *channel.next_send_gate.lock().unwrap() =
        Some((tokio_util::sync::CancellationToken::new(), release.clone()));
    tokio::time::timeout(
        std::time::Duration::from_millis(300),
        engine.execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "slow card input",
        ))),
    )
    .await
    .unwrap()
    .unwrap();
    (engine, agent, channel, gate, release)
}

#[tokio::test]
async fn runtime_pending_card_reconciles_completed_output_after_ack() {
    let (engine, _, channel, gate, release) = slow_pending_card().await;
    let count = channel.messages.lock().unwrap().len();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            item_id: "answer".into(),
            delta: "completed before card".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    assert!(engine.working_turns().await.is_empty());
    assert_eq!(
        channel.messages.lock().unwrap().len(),
        count,
        "do not send a second card while the first is pending"
    );
    release.cancel();
    apply_next_pending_input(&engine).await;
    assert_eq!(channel.messages.lock().unwrap().len(), count + 1);
    let completed_message = channel.updated().last().unwrap().0.clone();
    let messages = channel.messages.lock().unwrap();
    let completed = messages.get(&completed_message).unwrap();
    assert!(completed.body.contains("completed before card"));
    assert!(completed.actions.is_empty());
    let updated = channel.sent();
    let view = &updated.last().unwrap().1;
    assert!(view.body.contains("completed before card"));
    assert!(view.actions.is_empty());
}

#[tokio::test]
async fn runtime_pending_card_allows_stop_and_detach_before_delivery() {
    let (engine, agent, channel, gate, release) = slow_pending_card().await;
    for command in ["/stop", "/detach"] {
        tokio::time::timeout(
            std::time::Duration::from_millis(100),
            engine.execute_work(agentix_core::EngineWork::Inbound(inbound(
                "chat-a", command,
            ))),
        )
        .await
        .unwrap()
        .unwrap();
    }
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.as_str() == "stop:thr_a:turn_new")
            .count(),
        1
    );
    release.cancel();
    apply_next_pending_input(&engine).await;
    let updated = channel.updated();
    let view = &updated.last().unwrap().1;
    assert!(view.actions.is_empty());
    assert!(view.body.contains("previous session"));
}

#[tokio::test]
async fn runtime_pending_card_failure_does_not_lose_completed_output() {
    let (engine, _, channel, gate, release) = slow_pending_card().await;
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            item_id: "answer".into(),
            delta: "answer survives failed card".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    *channel.next_send_failures.lock().unwrap() = 1;
    release.cancel();
    apply_next_pending_input(&engine).await;
    assert!(
        channel
            .messages
            .lock()
            .unwrap()
            .values()
            .any(|view| view.body.contains("answer survives failed card")),
        "a failed progress card must not swallow the final answer"
    );
}

#[tokio::test]
async fn runtime_pending_card_exit_preserves_output_without_duplicate_turn_cards() {
    let (engine, _, channel, gate, release) = slow_pending_card().await;
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            item_id: "answer".into(),
            delta: "output before exit".into(),
        })
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        }))
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    release.cancel();
    apply_next_pending_input(&engine).await;
    let messages = channel.messages.lock().unwrap();
    assert_eq!(
        messages
            .values()
            .filter(|view| view.body.contains("output before exit"))
            .count(),
        1
    );
    assert!(
        messages
            .values()
            .filter(|view| view.body.contains("output before exit"))
            .all(|view| view.actions.is_empty())
    );
    assert_eq!(
        messages
            .values()
            .filter(|view| view.body.contains("slow card input"))
            .count(),
        1,
        "exit must finalize the original card rather than create another input card"
    );
}

#[tokio::test]
async fn runtime_pending_card_failure_after_exit_preserves_output() {
    let (engine, _, channel, gate, release) = slow_pending_card().await;
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            item_id: "answer".into(),
            delta: "output before exit".into(),
        })
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        }))
        .await
        .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    *channel.next_send_failures.lock().unwrap() = 1;
    release.cancel();
    apply_next_pending_input(&engine).await;
    let messages = channel.messages.lock().unwrap();
    assert_eq!(
        messages
            .values()
            .filter(|view| view.body.contains("output before exit"))
            .count(),
        1
    );
    assert!(
        messages
            .values()
            .filter(|view| view.body.contains("output before exit"))
            .all(|view| view.actions.is_empty())
    );
    assert_eq!(
        messages
            .values()
            .filter(|view| view.body.contains("slow card input"))
            .count(),
        1,
        "exit must finalize the original card rather than create another input card"
    );
}

#[tokio::test]
async fn runtime_pending_card_admitted_before_shutdown_cannot_restore_stop() {
    let (engine, _, channel, gate, release) = slow_pending_card().await;
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    release.cancel();
    let delivered = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        engine.next_pending_prompt(),
    )
    .await
    .unwrap();
    engine.cancel_pending_prompts().await.unwrap();
    engine.execute_work(delivered).await.unwrap();
    assert!(
        channel
            .updated()
            .iter()
            .all(|(_, view)| view.actions.is_empty()),
        "a card completion admitted before shutdown cannot enable Stop afterwards"
    );
}

#[tokio::test]
async fn runtime_pending_card_delivered_before_ack_reuses_early_turn() {
    let (engine, _, channel, gate, release) = slow_pending_card().await;
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            item_id: "answer".into(),
            delta: "early before ack".into(),
        })
        .await
        .unwrap();
    release.cancel();
    apply_next_pending_input(&engine).await;
    let count = channel.messages.lock().unwrap().len();
    assert!(
        channel
            .updated()
            .last()
            .unwrap()
            .1
            .body
            .contains("early before ack")
    );
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    assert_eq!(channel.messages.lock().unwrap().len(), count);
}

#[tokio::test]
async fn runtime_pending_card_from_exit_does_not_hold_resumed_output() {
    let (engine, _, channel, gate, release) = slow_pending_card().await;
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            item_id: "answer".into(),
            delta: "before exit".into(),
        })
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        }))
        .await
        .unwrap();
    let mut attach = inbound("chat-a", "/attach thr_a");
    attach.event_id = "reattach-after-exit".into();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(attach))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "turn_new".into(),
            item_id: "resumed".into(),
            delta: "resumed output".into(),
        })
        .await
        .unwrap();
    let displayed_before_old_card = channel
        .messages
        .lock()
        .unwrap()
        .values()
        .any(|view| view.body.contains("resumed output"));
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    release.cancel();
    apply_next_pending_input(&engine).await;
    assert!(
        displayed_before_old_card,
        "an exited generation of the attachment cannot hold resumed output"
    );
}

#[tokio::test]
async fn runtime_pending_queued_feedback_releases_dispatch_before_delivery() {
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;
    let (engine, _, channel, gate, _) = pending_runtime_input().await;
    let engine = Arc::new(engine);
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    *channel.next_send_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    let mut queued = tokio::spawn({
        let engine = engine.clone();
        async move {
            engine
                .execute_work(agentix_core::EngineWork::Inbound(inbound(
                    "chat-a",
                    "queued behind slow feedback",
                )))
                .await
        }
    });
    tokio::time::timeout(Duration::from_secs(1), entered.cancelled())
        .await
        .unwrap();
    let released = tokio::time::timeout(Duration::from_millis(250), &mut queued).await;
    let dispatched = match released {
        Ok(result) => {
            result.unwrap().unwrap();
            true
        }
        Err(_) => false,
    };
    // Release the fixture even when the old blocking implementation fails.
    release.cancel();
    gate.notify_one();
    if !dispatched {
        queued.await.unwrap().unwrap();
    }
    engine.cancel_pending_prompts().await.unwrap();
    assert!(
        dispatched,
        "queued feedback must not occupy the session dispatch lane"
    );
}

async fn wait_for_pending_feedback(channel: &FakeChannel, title: &str, text: &str, count: usize) {
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            let actual = channel
                .messages
                .lock()
                .unwrap()
                .values()
                .filter(|view| view.title.contains(title) && view.body.contains(text))
                .count();
            if actual == count {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("queued input feedback must reach the current state");
}

#[tokio::test]
async fn runtime_pending_queued_feedback_stop_updates_before_ack() {
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;
    let (engine, _, channel, _, _) = pending_runtime_input().await;
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    *channel.next_send_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "cancel slow queued receipt",
        )))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), entered.cancelled())
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_millis(100),
        engine.execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a", "/stop",
        ))),
    )
    .await
    .unwrap()
    .unwrap();
    release.cancel();
    wait_for_pending_feedback(&channel, "Input not sent", "cancel slow queued receipt", 1).await;
    engine.cancel_pending_prompts().await.unwrap();
}

#[tokio::test]
async fn runtime_pending_queued_feedback_recovers_failed_initial_send() {
    let (engine, _, channel, _, _) = pending_runtime_input().await;
    *channel.next_send_failures.lock().unwrap() = 1;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "failed queued receipt",
        )))
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while *channel.next_send_failures.lock().unwrap() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a", "/stop",
        )))
        .await
        .unwrap();
    wait_for_pending_feedback(&channel, "Input not sent", "failed queued receipt", 1).await;
    engine.cancel_pending_prompts().await.unwrap();
}

#[tokio::test]
async fn runtime_pending_queued_feedback_recovers_failed_final_update() {
    let (engine, _, channel, gate, _) = pending_runtime_input().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "failed final receipt update",
        )))
        .await
        .unwrap();
    wait_for_pending_feedback(&channel, "Queued", "failed final receipt update", 1).await;
    *channel.next_update_failures.lock().unwrap() = 1;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a", "/stop",
        )))
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while *channel.next_update_failures.lock().unwrap() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    gate.notify_one();
    apply_next_pending_input(&engine).await;
    wait_for_pending_feedback(&channel, "Input not sent", "failed final receipt update", 1).await;
    assert_eq!(
        channel
            .messages
            .lock()
            .unwrap()
            .values()
            .filter(|v| v.body.contains("failed final receipt update"))
            .count(),
        2
    );
    // An uncertain update retires the queued card; only the replacement is final.
    assert_eq!(
        channel
            .messages
            .lock()
            .unwrap()
            .values()
            .filter(|v| v.title.contains("Input not sent")
                && v.body.contains("failed final receipt update"))
            .count(),
        1
    );
    engine.cancel_pending_prompts().await.unwrap();
}

#[tokio::test]
async fn runtime_pending_queued_feedback_detach_updates_before_ack() {
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;
    let (engine, _, channel, _, _) = pending_runtime_input().await;
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    *channel.next_send_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "cancel slow queued receipt",
        )))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), entered.cancelled())
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_millis(100),
        engine.execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a", "/detach",
        ))),
    )
    .await
    .unwrap()
    .unwrap();
    release.cancel();
    wait_for_pending_feedback(&channel, "Input not sent", "cancel slow queued receipt", 1).await;
    engine.cancel_pending_prompts().await.unwrap();
}

#[tokio::test]
async fn runtime_pending_queued_feedback_switch_updates_before_ack() {
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;
    let (engine, _, channel, _, _) = pending_runtime_input().await;
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    *channel.next_send_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "cancel slow queued receipt",
        )))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), entered.cancelled())
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_millis(100),
        engine.execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "/attach thr_b",
        ))),
    )
    .await
    .unwrap()
    .unwrap();
    release.cancel();
    wait_for_pending_feedback(&channel, "Input not sent", "cancel slow queued receipt", 1).await;
    engine.cancel_pending_prompts().await.unwrap();
}

#[tokio::test]
async fn runtime_pending_queued_feedback_exit_updates_before_ack() {
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;
    let (engine, _, channel, _, _) = pending_runtime_input().await;
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    *channel.next_send_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "cancel slow queued receipt",
        )))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), entered.cancelled())
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_millis(100),
        engine.execute_work(agentix_core::EngineWork::Event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })),
    )
    .await
    .unwrap()
    .unwrap();
    release.cancel();
    wait_for_pending_feedback(&channel, "Input not sent", "cancel slow queued receipt", 1).await;
    engine.cancel_pending_prompts().await.unwrap();
}

#[tokio::test]
async fn runtime_pending_queued_feedback_shutdown_aborts_stalled_delivery() {
    use tokio_util::sync::CancellationToken;
    let (engine, _, channel, _, _) = pending_runtime_input().await;
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    *channel.next_send_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "shutdown queued receipt",
        )))
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), entered.cancelled())
        .await
        .unwrap();
    engine.cancel_pending_prompts().await.unwrap();
    drop(engine);
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while Arc::strong_count(&channel) > 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("shutdown must release the receipt worker channel owner");
    release.cancel();
    assert!(
        !channel
            .sent()
            .iter()
            .any(|(_, v)| v.body.contains("shutdown queued receipt"))
    );
}

#[tokio::test]
async fn runtime_pending_queued_feedback_displaced_updates_before_ack() {
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;
    let (engine, _, channel, _, _) = pending_runtime_input().await;
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    *channel.next_send_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "cancel slow queued receipt",
        )))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), entered.cancelled())
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_millis(100),
        engine.execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-b",
            "/attach thr_a",
        ))),
    )
    .await
    .unwrap()
    .unwrap();
    release.cancel();
    wait_for_pending_feedback(&channel, "Input not sent", "cancel slow queued receipt", 1).await;
    engine.cancel_pending_prompts().await.unwrap();
}

#[tokio::test]
async fn runtime_pending_queued_feedback_displacement_precedes_unsubscribe() {
    let (engine, agent, channel, _, _) = pending_runtime_input().await;
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-b",
            "/attach thr_b",
        )))
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "displaced while cleanup stalls",
        )))
        .await
        .unwrap();
    wait_for_pending_feedback(&channel, "Queued", "displaced while cleanup stalls", 1).await;
    *agent.unsubscribe_gate.lock().unwrap() = Some(Arc::new(tokio::sync::Notify::new()));
    let engine = Arc::new(engine);
    let switching = {
        let engine = engine.clone();
        tokio::spawn(async move {
            engine
                .execute_work(agentix_core::EngineWork::Inbound(inbound(
                    "chat-b",
                    "/attach thr_a",
                )))
                .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while !agent.calls().contains(&"unsubscribe:thr_b".to_owned()) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let cancelled = tokio::time::timeout(std::time::Duration::from_millis(250), async {
        loop {
            if channel.messages.lock().unwrap().values().any(|view| {
                view.title.contains("Input not sent")
                    && view.body.contains("displaced while cleanup stalls")
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .is_ok();
    switching.abort();
    let _ = switching.await;
    engine.cancel_pending_prompts().await.unwrap();
    assert!(
        cancelled,
        "displaced receipt cancellation must precede remote unsubscribe cleanup"
    );
}

#[tokio::test]
async fn attach_without_native_menu_skips_stalled_command_capabilities() {
    let mut adapter = FakeAgent::new();
    adapter.stalled_operation = Some("supports_command");
    let agent = Arc::new(adapter);
    let channel = Arc::new(FakeChannel {
        skip_native_menu_sync: true,
        ..Default::default()
    });
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    tokio::time::timeout(
        std::time::Duration::from_millis(250),
        engine.handle_inbound(inbound("chat-a", "/attach thr_a")),
    )
    .await
    .expect("unused menu metadata must not delay attachment feedback")
    .unwrap();
    assert!(
        !agent
            .calls()
            .iter()
            .any(|call| call.starts_with("supports_command:"))
    );
    assert!(channel.synced_menus.lock().unwrap().is_empty());
    assert!(
        channel
            .sent()
            .iter()
            .any(|(_, view)| view.body.contains("previous answer"))
    );
}

#[tokio::test]
async fn startup_and_resume_feedback_do_not_wait_for_menu_discovery() {
    for kind in [ChannelKind::Feishu, ChannelKind::Slack] {
        let mut adapter = FakeAgent::new();
        adapter.stalled_operation = Some("supports_command");
        let agent = Arc::new(adapter);
        let channel = Arc::new(FakeChannel {
            channel_kind: Some(kind),
            skip_native_menu_sync: true,
            ..Default::default()
        });
        let state = SqliteState::in_memory().await.unwrap();
        let conversation = ConversationRef::new(kind, "chat-a");
        state
            .attach(&conversation, &SessionId::new("thr_a"))
            .await
            .unwrap();
        let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
        assert_eq!(
            tokio::time::timeout(
                std::time::Duration::from_millis(250),
                engine.restore_bindings()
            )
            .await
            .expect("startup must skip unused menu discovery")
            .unwrap(),
            1
        );
        engine
            .handle_agent_event(AgentEvent::SessionExited {
                session_id: "thr_a".into(),
            })
            .await
            .unwrap();
        assert!(
            !agent
                .calls()
                .iter()
                .any(|call| call.starts_with("supports_command:"))
        );
        let engine = Arc::new(engine);
        let resume = tokio::spawn({
            let engine = engine.clone();
            async move {
                engine
                    .handle_agent_event(AgentEvent::SessionResumed {
                        session_id: "thr_a".into(),
                    })
                    .await
            }
        });
        let notified = tokio::time::timeout(std::time::Duration::from_millis(250), async {
            loop {
                if channel
                    .sent()
                    .iter()
                    .any(|(_, view)| view.title == "Codex session resumed")
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .is_ok();
        resume.abort();
        let _ = resume.await;
        assert!(notified, "resume feedback must precede menu discovery");
        assert_eq!(
            state.current_session(&conversation).await.unwrap(),
            Some(SessionId::new("thr_a"))
        );
        assert!(
            channel
                .sent()
                .iter()
                .any(|(_, view)| view.title == "Codex session resumed")
        );
    }
}

#[tokio::test]
async fn slow_menu_releases_session_work_and_keeps_latest_binding_menu() {
    use tokio_util::sync::CancellationToken;
    let channel = Arc::new(FakeChannel::default());
    let engine = Arc::new(Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    ));
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    *channel.next_menu_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    let mut resume = tokio::spawn({
        let engine = engine.clone();
        async move {
            engine
                .execute_work(agentix_core::EngineWork::Event(
                    AgentEvent::SessionResumed {
                        session_id: "thr_a".into(),
                    },
                ))
                .await
        }
    });
    entered.cancelled().await;
    let finished = tokio::time::timeout(std::time::Duration::from_millis(250), &mut resume).await;
    if finished.is_err() {
        release.cancel();
        resume.await.unwrap().unwrap();
        panic!("slow menu must release the session operation queue");
    }
    finished.unwrap().unwrap().unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_b"))
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/detach "))
        .await
        .unwrap();
    let before = channel.menus.lock().unwrap().len();
    release.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if channel.menus.lock().unwrap().len() >= before + 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let menus = channel.menus.lock().unwrap();
    assert_eq!(
        menus.len(),
        before + 2,
        "intermediate menus must be coalesced"
    );
    assert!(
        !menus
            .last()
            .unwrap()
            .commands
            .iter()
            .any(|command| command.name == "current")
    );
}

#[tokio::test]
async fn slow_explicit_menu_is_corrected_by_attach_without_native_sync() {
    let channel = Arc::new(FakeChannel {
        skip_native_menu_sync: true,
        ..Default::default()
    });
    let engine = Arc::new(Engine::new(
        Arc::new(FakeAgent::new()),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    ));
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let entered = tokio_util::sync::CancellationToken::new();
    let release = tokio_util::sync::CancellationToken::new();
    *channel.next_menu_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    assert!(entered.is_cancelled());
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_b"))
        .await
        .unwrap();
    release.cancel();
    tokio::time::timeout(std::time::Duration::from_millis(250), async {
        loop {
            if channel
                .session_commands()
                .last()
                .is_some_and(|(_, attached)| *attached)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("late detached menu must be corrected even without native menu sync");
}

#[tokio::test]
async fn slow_menu_worker_is_cancelled_on_shutdown_and_drop() {
    for shutdown in [true, false] {
        let channel = Arc::new(FakeChannel::default());
        let engine = Engine::new(
            Arc::new(FakeAgent::new()),
            SqliteState::in_memory().await.unwrap(),
            vec![channel.clone()],
        );
        let entered = tokio_util::sync::CancellationToken::new();
        let release = tokio_util::sync::CancellationToken::new();
        *channel.next_menu_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
        engine
            .handle_inbound(inbound("chat-a", "/attach thr_a"))
            .await
            .unwrap();
        assert!(entered.is_cancelled());
        if shutdown {
            engine.cancel_pending_prompts().await.unwrap();
        }
        drop(engine);
        release.cancel();
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert!(
            channel.menus.lock().unwrap().is_empty(),
            "cancelled worker published a menu"
        );
    }
}

#[tokio::test]
async fn stale_menu_discovery_is_cancelled_after_detach() {
    let mut adapter = FakeAgent::new();
    adapter.stalled_operation = Some("supports_command");
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(adapter),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    tokio::time::timeout(
        std::time::Duration::from_millis(250),
        engine.handle_inbound(inbound("chat-a", "/attach thr_a")),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(channel.menus.lock().unwrap().is_empty());
    tokio::time::timeout(
        std::time::Duration::from_millis(250),
        engine.handle_inbound(inbound("chat-a", "/detach")),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(channel.session_commands().len(), 1);
    assert!(!channel.session_commands().last().unwrap().1);
}

#[tokio::test]
async fn reload_preserves_slow_menu_serialization() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    let entered = tokio_util::sync::CancellationToken::new();
    let release = tokio_util::sync::CancellationToken::new();
    *channel.next_menu_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    assert!(entered.is_cancelled());
    let mut next = Engine::new(agent, state, vec![channel.clone()]);
    next.inherit_runtime(&engine);
    drop(engine);
    next.handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    assert!(channel.menus.lock().unwrap().is_empty());
    release.cancel();
    tokio::time::timeout(std::time::Duration::from_millis(250), async {
        loop {
            if channel.session_commands().len() == 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!channel.session_commands().last().unwrap().1);
}

#[tokio::test]
async fn detach_feedback_and_next_attachment_do_not_wait_for_old_unsubscribe() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Arc::new(Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    ));
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    *agent.unsubscribe_gate.lock().unwrap() = Some(release.clone());
    let mut detach = tokio::spawn({
        let engine = engine.clone();
        async move { engine.handle_inbound(inbound("chat-a", "/detach")).await }
    });
    let detached = tokio::time::timeout(std::time::Duration::from_millis(250), &mut detach).await;
    if detached.is_err() {
        release.notify_one();
        detach.await.unwrap().unwrap();
        panic!("detach must release session operations before remote unsubscribe completes");
    }
    detached.unwrap().unwrap().unwrap();
    assert!(
        channel
            .sent()
            .iter()
            .any(|(_, view)| view.body.starts_with("Detached from"))
    );
    tokio::time::timeout(
        std::time::Duration::from_millis(250),
        engine.handle_inbound(inbound("chat-a", "/attach thr_b")),
    )
    .await
    .expect("the new session must not wait for old cleanup")
    .unwrap();
    release.notify_one();
}

#[tokio::test]
async fn reattach_waits_for_owned_cleanup_and_announces_progress_across_reload() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    *agent.unsubscribe_gate.lock().unwrap() = Some(release.clone());
    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    let mut next = Engine::new(agent.clone(), state, vec![channel.clone()]);
    next.inherit_runtime(&engine);
    drop(engine);
    let next = Arc::new(next);
    let attach = tokio::spawn({
        let next = next.clone();
        async move {
            next.handle_inbound(inbound("chat-a", "/attach thr_a "))
                .await
        }
    });
    tokio::time::timeout(std::time::Duration::from_millis(250), async {
        loop {
            if channel
                .sent()
                .iter()
                .any(|(_, view)| view.title == "Reattaching session")
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.as_str() == "attach:thr_a")
            .count(),
        1,
        "new subscription overtook unfinished unsubscribe"
    );
    assert!(!attach.is_finished());
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_millis(250), attach)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.as_str() == "attach:thr_a")
            .count(),
        2
    );
}

#[tokio::test]
async fn subscription_cleanup_drops_its_backend_owner_on_shutdown() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    *agent.unsubscribe_gate.lock().unwrap() = Some(Arc::new(tokio::sync::Notify::new()));
    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    engine.cancel_pending_prompts().await.unwrap();
    let weak = Arc::downgrade(&agent);
    drop(agent);
    drop(engine);
    tokio::time::timeout(std::time::Duration::from_millis(250), async {
        loop {
            if weak.upgrade().is_none() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("shutdown leaked the unsubscribe worker's backend owner");
}

async fn check_runtime_reattachment(action: &str, expected: Option<&str>) {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Arc::new(Engine::new(
        agent.clone(),
        state.clone(),
        vec![channel.clone()],
    ));
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    *agent.unsubscribe_gate.lock().unwrap() = Some(release.clone());
    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    let mut attach = tokio::spawn({
        let engine = engine.clone();
        async move {
            engine
                .execute_work(agentix_core::EngineWork::Inbound(inbound(
                    "chat-a",
                    "/attach thr_a ",
                )))
                .await
        }
    });
    let dispatched = tokio::time::timeout(std::time::Duration::from_millis(250), &mut attach).await;
    if dispatched.is_err() {
        release.notify_one();
        attach.await.unwrap().unwrap();
        panic!("pending reattachment must release the operation queue");
    }
    dispatched.unwrap().unwrap().unwrap();
    // Claim the completion before cancellation to cover work already admitted
    // to the runtime but not yet holding its conversation reservation.
    release.notify_one();
    let completion = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        engine.next_pending_prompt(),
    )
    .await
    .unwrap();
    if action == "shutdown" {
        engine.cancel_pending_prompts().await.unwrap();
    } else if !action.is_empty() {
        engine
            .execute_work(agentix_core::EngineWork::Inbound(inbound("chat-a", action)))
            .await
            .unwrap();
    }
    engine.execute_work(completion).await.unwrap();
    assert_eq!(
        state
            .current_session(&ConversationRef::new(ChannelKind::Telegram, "chat-a"))
            .await
            .unwrap(),
        expected.map(SessionId::new)
    );
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|call| call.as_str() == "attach:thr_a")
            .count(),
        if expected == Some("thr_a") { 2 } else { 1 }
    );
}

#[tokio::test]
async fn runtime_reattach_releases_cleanup_wait_and_cancellation_fences_completion() {
    check_runtime_reattachment("/cancel", None).await;
}

#[tokio::test]
async fn runtime_reattach_completes_after_cleanup() {
    check_runtime_reattachment("", Some("thr_a")).await;
}

#[tokio::test]
async fn runtime_reattach_does_not_override_a_later_attachment() {
    check_runtime_reattachment("/attach thr_b", Some("thr_b")).await;
}

#[tokio::test]
async fn runtime_reattach_detach_cancels_claimed_completion() {
    check_runtime_reattachment("/detach ", None).await;
}

#[tokio::test]
async fn runtime_reattach_shutdown_cancels_claimed_completion() {
    check_runtime_reattachment("shutdown", None).await;
}

async fn check_reattachment_input(action: Option<&str>) {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    *agent.unsubscribe_gate.lock().unwrap() = Some(release.clone());
    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "/attach thr_a ",
        )))
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "continue after reconnect",
        )))
        .await
        .unwrap();
    assert!(
        !agent
            .calls()
            .iter()
            .any(|call| call.contains("continue after reconnect"))
    );
    if let Some(action) = action {
        engine
            .execute_work(agentix_core::EngineWork::Inbound(inbound("chat-a", action)))
            .await
            .unwrap();
    }
    release.notify_one();
    for _ in 0..if action.is_some() && action != Some("/stop") {
        1
    } else {
        2
    } {
        let work = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            engine.next_pending_prompt(),
        )
        .await
        .unwrap();
        engine.execute_work(work).await.unwrap();
    }
    assert_eq!(
        action.is_none(),
        agent
            .calls()
            .iter()
            .any(|call| call.contains("continue after reconnect"))
    );
    if action == Some("/stop") {
        engine
            .execute_work(agentix_core::EngineWork::Inbound(inbound(
                "chat-a",
                "new input after stopped reconnect",
            )))
            .await
            .unwrap();
        assert!(
            agent
                .calls()
                .iter()
                .any(|call| call.contains("new input after stopped reconnect"))
        );
    }
}

#[tokio::test]
async fn runtime_reattach_queues_input_until_the_target_is_attached() {
    check_reattachment_input(None).await;
}

#[tokio::test]
async fn runtime_reattach_cancellation_does_not_send_queued_input() {
    check_reattachment_input(Some("/cancel")).await;
}

#[tokio::test]
async fn runtime_reattach_switch_does_not_send_queued_input_to_another_session() {
    check_reattachment_input(Some("/attach thr_b")).await;
}

#[tokio::test]
async fn runtime_reattach_preserves_input_order_across_reload() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    *agent.unsubscribe_gate.lock().unwrap() = Some(release.clone());
    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "/attach thr_a ",
        )))
        .await
        .unwrap();
    for prompt in ["reconnect-first", "reconnect-second"] {
        engine
            .execute_work(agentix_core::EngineWork::Inbound(inbound("chat-a", prompt)))
            .await
            .unwrap();
    }
    let mut next = Engine::new(agent.clone(), state, vec![channel]);
    next.inherit_runtime(&engine);
    drop(engine);
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while !agent
            .calls()
            .iter()
            .any(|call| call.ends_with("reconnect-second"))
        {
            next.execute_work(next.next_pending_prompt().await)
                .await
                .unwrap();
        }
    })
    .await
    .expect("queued inputs did not survive reload");
    let inputs = agent
        .calls()
        .into_iter()
        .filter(|call| call.contains("reconnect-"))
        .collect::<Vec<_>>();
    assert_eq!(inputs.len(), 2);
    assert!(inputs[0].ends_with("reconnect-first"));
    assert!(inputs[1].ends_with("reconnect-second"));
}

#[tokio::test]
async fn runtime_reattach_failure_marks_waiting_input_unsent() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    *agent.unsubscribe_gate.lock().unwrap() = Some(release.clone());
    engine
        .handle_inbound(inbound("chat-a", "/detach"))
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "/attach thr_a ",
        )))
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "input before failed reconnect",
        )))
        .await
        .unwrap();
    agent
        .rejected_attachments
        .lock()
        .unwrap()
        .push(SessionId::new("thr_a"));
    release.notify_one();
    for _ in 0..2 {
        let work = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            engine.next_pending_prompt(),
        )
        .await
        .unwrap();
        engine.execute_work(work).await.unwrap();
    }
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if channel.sent().iter().any(|(_, view)| {
                view.title == "Agentix · Input not sent"
                    && view.body.contains("input before failed reconnect")
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("failure did not update the queued receipt");
    assert!(
        !agent
            .calls()
            .iter()
            .any(|call| call.contains("input before failed reconnect"))
    );
}

#[tokio::test]
async fn runtime_stop_cancels_input_waiting_for_reattachment() {
    check_reattachment_input(Some("/stop")).await;
}

async fn check_runtime_initial_attachment(history: bool, action: &str, expected: Option<&str>) {
    let release = Arc::new(tokio::sync::Notify::new());
    let mut adapter = FakeAgent::new();
    if history {
        adapter.history_gate = Some(release.clone());
    } else {
        adapter.attach_gate = Some(release.clone());
    }
    let agent = Arc::new(adapter);
    let channel = Arc::new(FakeChannel::default());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Arc::new(Engine::new(
        agent.clone(),
        state.clone(),
        vec![channel.clone()],
    ));
    let mut attach = tokio::spawn({
        let engine = engine.clone();
        async move {
            engine
                .execute_work(agentix_core::EngineWork::Inbound(inbound(
                    "chat-a",
                    "/attach thr_b",
                )))
                .await
        }
    });
    let dispatched = tokio::time::timeout(std::time::Duration::from_millis(250), &mut attach).await;
    if dispatched.is_err() {
        release.notify_one();
        attach.await.unwrap().unwrap();
        panic!("initial attachment preparation must release the operation queue");
    }
    dispatched.unwrap().unwrap().unwrap();
    if action == "exit" {
        engine
            .execute_work(agentix_core::EngineWork::Event(AgentEvent::SessionExited {
                session_id: "thr_b".into(),
            }))
            .await
            .unwrap();
    } else if action == "wrong-client-new" {
        engine
            .execute_work(agentix_core::EngineWork::Event(
                AgentEvent::SessionSwitchStarted {
                    session_id: "thr_b".into(),
                    client_id: "unrelated-client".into(),
                },
            ))
            .await
            .unwrap();
    } else if !action.is_empty() {
        engine
            .execute_work(agentix_core::EngineWork::Inbound(inbound("chat-a", action)))
            .await
            .unwrap();
    }
    release.notify_one();
    let completion = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        engine.next_pending_prompt(),
    )
    .await
    .unwrap();
    engine.execute_work(completion).await.unwrap();
    assert_eq!(
        state
            .current_session(&ConversationRef::new(ChannelKind::Telegram, "chat-a"))
            .await
            .unwrap(),
        expected.map(SessionId::new)
    );
}

#[tokio::test]
async fn runtime_initial_attachment_releases_slow_subscription() {
    check_runtime_initial_attachment(false, "", Some("thr_b")).await;
}

#[tokio::test]
async fn runtime_initial_attachment_releases_slow_history() {
    check_runtime_initial_attachment(true, "", Some("thr_b")).await;
}

#[tokio::test]
async fn runtime_initial_attachment_cancel_fences_slow_subscription() {
    check_runtime_initial_attachment(false, "/cancel", None).await;
}

#[tokio::test]
async fn runtime_initial_attachment_switch_fences_slow_history() {
    check_runtime_initial_attachment(true, "/attach thr_a", Some("thr_a")).await;
}

#[tokio::test]
async fn runtime_initial_attachment_exit_fences_slow_history() {
    check_runtime_initial_attachment(true, "exit", None).await;
}

#[tokio::test]
async fn runtime_initial_attachment_later_conversation_wins() {
    let release = Arc::new(tokio::sync::Notify::new());
    let mut adapter = FakeAgent::new();
    adapter.attach_gate = Some(release.clone());
    let agent = Arc::new(adapter);
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(
        agent.clone(),
        state.clone(),
        vec![Arc::new(FakeChannel::default())],
    );
    for chat in ["chat-a", "chat-b"] {
        engine
            .execute_work(agentix_core::EngineWork::Inbound(inbound(
                chat,
                "/attach thr_b",
            )))
            .await
            .unwrap();
    }
    release.notify_one();
    let first = engine.next_pending_prompt().await;
    release.notify_one();
    let second = engine.next_pending_prompt().await;
    engine.execute_work(second).await.unwrap();
    engine.execute_work(first).await.unwrap();
    assert_eq!(
        state
            .current_session(&ConversationRef::new(ChannelKind::Telegram, "chat-a"))
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        state
            .current_session(&ConversationRef::new(ChannelKind::Telegram, "chat-b"))
            .await
            .unwrap(),
        Some(SessionId::new("thr_b"))
    );
    assert!(!agent.calls().iter().any(|call| call == "unsubscribe:thr_b"));
}

#[tokio::test]
async fn runtime_initial_attachment_new_keeps_replacement_intent() {
    let release = Arc::new(tokio::sync::Notify::new());
    let mut adapter = FakeAgent::new();
    adapter.history_gate = Some(release.clone());
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(
        Arc::new(adapter),
        state.clone(),
        vec![Arc::new(FakeChannel::default())],
    );
    for command in ["/attach thr_a", "/attach thr_b", "/new"] {
        engine
            .execute_work(agentix_core::EngineWork::Inbound(inbound(
                "chat-a", command,
            )))
            .await
            .unwrap();
    }
    release.notify_one();
    engine
        .execute_work(engine.next_pending_prompt().await)
        .await
        .unwrap();
    assert_eq!(
        state
            .current_session(&ConversationRef::new(ChannelKind::Telegram, "chat-a"))
            .await
            .unwrap(),
        Some(SessionId::new("thr_a"))
    );
}

#[tokio::test]
async fn runtime_initial_attachment_queues_ordered_input_across_reload() {
    let release = Arc::new(tokio::sync::Notify::new());
    let mut adapter = FakeAgent::new();
    adapter.attach_gate = Some(release.clone());
    let agent = Arc::new(adapter);
    let state = SqliteState::in_memory().await.unwrap();
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    for text in ["/attach thr_b", "initial-first", "initial-second"] {
        engine
            .execute_work(agentix_core::EngineWork::Inbound(inbound("chat-a", text)))
            .await
            .unwrap();
    }
    assert!(!agent.calls().iter().any(|call| call.starts_with("start:")));
    let mut next = Engine::new(agent.clone(), state, vec![channel]);
    next.inherit_runtime(&engine);
    drop(engine);
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while !agent
            .calls()
            .iter()
            .any(|call| call.ends_with("initial-second"))
        {
            next.execute_work(next.next_pending_prompt().await)
                .await
                .unwrap();
        }
    })
    .await
    .unwrap();
    let inputs = agent
        .calls()
        .into_iter()
        .filter(|call| call.ends_with("initial-first") || call.ends_with("initial-second"))
        .collect::<Vec<_>>();
    assert_eq!(
        inputs,
        [
            "start:thr_b:initial-first",
            "steer:thr_b:turn_new:initial-second"
        ]
    );
}

#[tokio::test]
async fn runtime_initial_attachment_preserves_content_received_during_history() {
    let release = Arc::new(tokio::sync::Notify::new());
    let mut adapter = FakeAgent::new();
    adapter.history_gate = Some(release.clone());
    let agent = Arc::new(adapter);
    agent.history_turns.lock().unwrap().clear();
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent,
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a",
            "/attach thr_b",
        )))
        .await
        .unwrap();
    for event in [
        AgentEvent::TurnStarted {
            session_id: "thr_b".into(),
            turn_id: "first-live".into(),
        },
        AgentEvent::ItemCompleted {
            session_id: "thr_b".into(),
            turn_id: "first-live".into(),
            item: ItemSummary {
                id: "input-1".into(),
                kind: "userMessage".into(),
                text: Some("live question".into()),
                status: None,
            },
        },
        AgentEvent::AgentMessageDelta {
            session_id: "thr_b".into(),
            turn_id: "first-live".into(),
            item_id: "answer-1".into(),
            delta: "live answer".into(),
        },
    ] {
        engine
            .execute_work(agentix_core::EngineWork::Event(event))
            .await
            .unwrap();
    }
    release.notify_one();
    engine
        .execute_work(engine.next_pending_prompt().await)
        .await
        .unwrap();
    let sent = channel.sent();
    let live = sent
        .iter()
        .find(|(_, view)| {
            view.sections
                .iter()
                .any(|section| section.body.contains("live answer"))
        })
        .expect("content arriving during history must survive attachment");
    assert!(
        live.1
            .sections
            .iter()
            .any(|section| section.body.contains("live question"))
    );
    assert!(live.1.actions.iter().any(|action| action.label == "Stop"));
}

#[tokio::test]
async fn runtime_initial_attachment_ignores_another_clients_new() {
    check_runtime_initial_attachment(true, "wrong-client-new", Some("thr_b")).await;
}

#[tokio::test]
async fn runtime_initial_attachment_keeps_subscription_when_previous_owner_detaches() {
    let release = Arc::new(tokio::sync::Notify::new());
    let mut adapter = FakeAgent::new();
    adapter.history_gate = Some(release.clone());
    let agent = Arc::new(adapter);
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(
        agent.clone(),
        state.clone(),
        vec![Arc::new(FakeChannel::default())],
    );
    release.notify_one();
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_b"))
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-b",
            "/attach thr_b",
        )))
        .await
        .unwrap();
    engine
        .execute_work(agentix_core::EngineWork::Inbound(inbound(
            "chat-a", "/detach",
        )))
        .await
        .unwrap();
    release.notify_one();
    engine
        .execute_work(engine.next_pending_prompt().await)
        .await
        .unwrap();
    tokio::task::yield_now().await;
    assert_eq!(
        state
            .current_session(&ConversationRef::new(ChannelKind::Telegram, "chat-b"))
            .await
            .unwrap(),
        Some(SessionId::new("thr_b"))
    );
    assert!(
        !agent.calls().iter().any(|call| call == "unsubscribe:thr_b"),
        "old-owner cleanup must not close the new subscription"
    );
}

#[tokio::test]
async fn session_card_titles_are_consistent_across_registry_history_and_live_output() {
    use agentix_core::{AgentKind, AgentRegistry};

    for registry in [false, true] {
        for named in [false, true] {
            let fake = Arc::new(FakeAgent::new());
            fake.sessions.lock().unwrap()[0].id =
                SessionId::new("01a0a546-d665-7340-b48b-a87a06f0e125");
            if !named {
                fake.sessions.lock().unwrap()[0].name = None;
            }
            let agent: Arc<dyn AgentAdapter> = if registry {
                Arc::new(AgentRegistry::new(vec![(AgentKind::Codex, fake)]).unwrap())
            } else {
                fake
            };
            let channel = Arc::new(FakeChannel::default());
            let engine = Engine::new(
                agent,
                SqliteState::in_memory().await.unwrap(),
                vec![channel.clone()],
            );
            let session = if registry {
                "codex:01a0a546-d665-7340-b48b-a87a06f0e125"
            } else {
                "01a0a546-d665-7340-b48b-a87a06f0e125"
            };
            let expected = if named {
                "Codex · 01a0a546 · Parser cleanup"
            } else {
                "Codex · 01a0a546"
            };
            engine
                .handle_inbound(inbound("chat-a", "/sessions"))
                .await
                .unwrap();
            let picker = channel.sent()[0].1.clone();
            assert_eq!(
                picker.title,
                if named {
                    "Codex · Parser cleanup"
                } else {
                    "Codex · parser"
                }
            );
            assert!(picker.body.contains("01a0a546"));
            engine
                .handle_inbound(inbound("chat-a", &format!("/attach {session}")))
                .await
                .unwrap();
            let history = channel.sent().last().unwrap().1.clone();
            assert_eq!(history.title, expected);
            assert_eq!(
                history.subtitle.as_deref(),
                Some("Turn turn_his · Completed")
            );
            engine
                .handle_agent_event(AgentEvent::AgentMessageDelta {
                    session_id: session.into(),
                    turn_id: "turn_live".into(),
                    item_id: "answer".into(),
                    delta: "Hello".into(),
                })
                .await
                .unwrap();
            engine
                .handle_agent_event(AgentEvent::TurnCompleted {
                    session_id: session.into(),
                    turn_id: "turn_live".into(),
                    status: TurnStatus::Completed,
                    error: None,
                })
                .await
                .unwrap();
            let live = channel.sent().last().unwrap().1.clone();
            assert_eq!(live.title, expected);
            assert_eq!(
                live.subtitle.as_deref(),
                Some("Turn turn_liv · Completed in 0s")
            );
        }
    }
}

#[tokio::test]
async fn background_worker_panic_releases_capacity() {
    let mut adapter = FakeAgent::new();
    adapter.history_panics = Some("injected adapter panic");
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(adapter),
        SqliteState::in_memory().await.unwrap(),
        vec![channel],
    );
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_b".into(),
            turn_id: "panic".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_millis(200),
        settle_background(&engine),
    )
    .await
    .expect("a panicked adapter must not strand a worker slot");
}

#[tokio::test]
async fn background_queue_bounds_deduplicates_and_cancels_under_pressure() {
    let mut adapter = FakeAgent::new();
    adapter.history_gate = Some(Arc::new(tokio::sync::Notify::new()));
    let agent = Arc::new(adapter);
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel],
    );
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    for index in 0..100 {
        for _ in 0..2 {
            engine
                .handle_agent_event(AgentEvent::TurnCompleted {
                    session_id: "thr_b".into(),
                    turn_id: format!("turn_{index}"),
                    status: TurnStatus::Completed,
                    error: None,
                })
                .await
                .unwrap();
        }
    }
    let stats = engine.background_completion_statistics();
    assert_eq!(stats.active, 4);
    assert_eq!(stats.queued, 60);
    assert_eq!(stats.rejected, 72);
    assert!(
        agent
            .calls()
            .iter()
            .filter(|call| call.starts_with("history:"))
            .count()
            <= 4
    );
    engine.cancel_background_completions();
    let stats = engine.background_completion_statistics();
    assert_eq!(stats.active + stats.queued, 0);
}

#[tokio::test]
async fn background_generation_change_discards_late_result() {
    let mut adapter = FakeAgent::new();
    let release = Arc::new(tokio::sync::Notify::new());
    adapter.history_gate = Some(release.clone());
    let agent = Arc::new(adapter);
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_b".into(),
            turn_id: "turn_history".into(),
            status: TurnStatus::Failed,
            error: Some("backend failed".into()),
        })
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while !channel
            .sent()
            .iter()
            .any(|(_, view)| view.body.contains("Loading turn content"))
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let loading = channel.sent().last().unwrap().1.clone();
    assert!(
        !loading.body.contains("Turn completed."),
        "a failed turn must not claim success"
    );
    let before = channel.updated().len();
    agent
        .generation
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    release.notify_one();
    settle_background(&engine).await;
    assert_eq!(channel.updated().len(), before);
}

#[tokio::test]
async fn background_cached_prompt_and_answer_skip_history() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "cached".into(),
        })
        .await
        .unwrap();
    for (id, kind, text) in [
        ("u", "userMessage", "cached question"),
        ("a", "agentMessage", "cached answer"),
    ] {
        engine
            .handle_agent_event(AgentEvent::ItemCompleted {
                session_id: "thr_a".into(),
                turn_id: "cached".into(),
                item: ItemSummary {
                    id: id.into(),
                    kind: kind.into(),
                    text: Some(text.into()),
                    status: Some("completed".into()),
                },
            })
            .await
            .unwrap();
    }
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_b"))
        .await
        .unwrap();
    let before = agent.history_cursors().len();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "cached".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    settle_background(&engine).await;
    assert_eq!(
        agent.history_cursors().len(),
        before,
        "complete local content avoids remote history"
    );
    let messages = channel.messages.lock().unwrap();
    let view = messages
        .values()
        .find(|view| {
            view.body.contains("cached answer")
                && view.status == agentix_core::ViewStatus::Background
        })
        .unwrap();
    assert!(view.body.contains("cached question"));
}

/// Repeatable local admission benchmark; run with --release --ignored --nocapture.
#[tokio::test]
#[ignore = "release-mode background completion latency benchmark"]
#[allow(clippy::too_many_lines)]
async fn benchmark_background_completion_admission() {
    use std::time::Instant;
    const SAMPLES: usize = 256;
    for mode in [
        "cached",
        "immediate_history",
        "stalled_history",
        "duplicate_stalled",
    ] {
        let mut adapter = FakeAgent::new();
        if mode.contains("stalled") {
            adapter.history_gate = Some(Arc::new(tokio::sync::Notify::new()));
        }
        let agent = Arc::new(adapter);
        let channel = Arc::new(FakeChannel::default());
        let engine = Engine::new(
            agent.clone(),
            SqliteState::in_memory().await.unwrap(),
            vec![channel],
        );
        engine
            .handle_inbound(inbound("chat-a", "/help"))
            .await
            .unwrap();
        if mode == "cached" {
            engine
                .handle_inbound(inbound("chat-a", "/attach thr_a"))
                .await
                .unwrap();
            for index in 0..SAMPLES {
                let turn_id = format!("bench_{index}");
                engine
                    .handle_agent_event(AgentEvent::TurnStarted {
                        session_id: "thr_a".into(),
                        turn_id: turn_id.clone(),
                    })
                    .await
                    .unwrap();
                for (id, kind, text) in [
                    ("u", "userMessage", "cached question"),
                    ("a", "agentMessage", "cached answer"),
                ] {
                    engine
                        .handle_agent_event(AgentEvent::ItemCompleted {
                            session_id: "thr_a".into(),
                            turn_id: turn_id.clone(),
                            item: ItemSummary {
                                id: id.into(),
                                kind: kind.into(),
                                text: Some(text.into()),
                                status: Some("completed".into()),
                            },
                        })
                        .await
                        .unwrap();
                }
            }
            engine
                .handle_inbound(inbound("chat-a", "/attach thr_b"))
                .await
                .unwrap();
        }
        let reads_before = agent.history_cursors().len();
        let mut micros = Vec::with_capacity(SAMPLES);
        for index in 0..SAMPLES {
            let turn_id = if mode == "duplicate_stalled" {
                "same".to_owned()
            } else {
                format!("bench_{index}")
            };
            if mode == "immediate_history" {
                agent.history_turns.lock().unwrap()[0].id = turn_id.clone();
            }
            let start = Instant::now();
            engine
                .handle_agent_event(AgentEvent::TurnCompleted {
                    session_id: if mode == "cached" { "thr_a" } else { "thr_b" }.into(),
                    turn_id,
                    status: TurnStatus::Completed,
                    error: None,
                })
                .await
                .unwrap();
            micros.push(start.elapsed().as_secs_f64() * 1_000_000.0);
            if !mode.contains("stalled") {
                tokio::time::timeout(std::time::Duration::from_secs(1), async {
                    while engine.background_completion_statistics().active
                        + engine.background_completion_statistics().queued
                        != 0
                    {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
            }
        }
        micros.sort_by(f64::total_cmp);
        let stats = engine.background_completion_statistics();
        println!(
            "{mode}: n={SAMPLES} p50_us={:.2} p95_us={:.2} p99_us={:.2} max_us={:.2} active={} queued={} rejected={} reads={}",
            micros[SAMPLES / 2],
            micros[SAMPLES * 95 / 100],
            micros[SAMPLES * 99 / 100],
            micros[SAMPLES - 1],
            stats.active,
            stats.queued,
            stats.rejected,
            agent.history_cursors().len() - reads_before
        );
        assert!(stats.active <= 4 && stats.active + stats.queued <= 64);
        if mode == "cached" {
            assert_eq!(agent.history_cursors().len(), reads_before);
        }
        engine.cancel_background_completions();
    }
}

#[tokio::test]
async fn background_shared_query_isolates_recipient_delivery_failure() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    for chat in ["chat-a", "chat-b"] {
        engine.handle_inbound(inbound(chat, "/help")).await.unwrap();
    }
    *channel.next_send_failures.lock().unwrap() = 1;
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_b".into(),
            turn_id: "turn_history".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    settle_background(&engine).await;
    assert_eq!(
        agent.history_cursors().len(),
        1,
        "recipients share a single content query"
    );
    assert_eq!(
        channel
            .sent()
            .iter()
            .filter(|(_, view)| view.status == agentix_core::ViewStatus::Background)
            .count(),
        1,
        "one failed recipient cannot suppress another recipient"
    );
}

#[tokio::test]
async fn background_overlapping_turns_keep_content_and_dedup_separate() {
    let mut adapter = FakeAgent::with_history(
        ["first", "second"]
            .into_iter()
            .map(|turn| TurnSummary {
                id: turn.into(),
                status: TurnStatus::Completed,
                user_text: Some(format!("question {turn}")),
                agent_text: Some(format!("answer {turn}")),
                tools: vec![],
                items: vec![],
            })
            .collect(),
    );
    let release = Arc::new(tokio::sync::Notify::new());
    adapter.history_gate = Some(release.clone());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(adapter),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    for turn in ["first", "second"] {
        engine
            .handle_agent_event(AgentEvent::TurnCompleted {
                session_id: "thr_b".into(),
                turn_id: turn.into(),
                status: TurnStatus::Completed,
                error: None,
            })
            .await
            .unwrap();
    }
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while channel
            .sent()
            .iter()
            .filter(|(_, view)| view.body.contains("Loading turn content"))
            .count()
            != 2
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    release.notify_waiters();
    settle_background(&engine).await;
    for turn in ["first", "second"] {
        let messages = channel.messages.lock().unwrap();
        let view = messages
            .values()
            .find(|view| {
                view.subtitle
                    .as_deref()
                    .is_some_and(|subtitle| subtitle.contains(turn))
            })
            .unwrap();
        assert!(view.body.contains(&format!("answer {turn}")));
        assert_eq!(view.body.matches(&format!("answer {turn}")).count(), 1);
    }
    let before = channel.sent().len();
    for turn in ["second", "first"] {
        engine
            .handle_agent_event(AgentEvent::TurnCompleted {
                session_id: "thr_b".into(),
                turn_id: turn.into(),
                status: TurnStatus::Completed,
                error: None,
            })
            .await
            .unwrap();
    }
    settle_background(&engine).await;
    assert_eq!(channel.sent().len(), before);
}

#[tokio::test]
async fn background_empty_cached_turn_reports_missing_content() {
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(FakeAgent::with_history(vec![])),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/help"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_b".into(),
            turn_id: "empty".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_b".into(),
            turn_id: "empty".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    settle_background(&engine).await;
    assert!(
        channel
            .sent()
            .last()
            .unwrap()
            .1
            .body
            .contains("Turn content is unavailable.")
    );
}

#[tokio::test]
async fn background_partial_cached_answer_is_completed_from_history() {
    let agent = Arc::new(FakeAgent::with_history(vec![TurnSummary {
        id: "partial".into(),
        status: TurnStatus::Completed,
        user_text: Some("question".into()),
        agent_text: Some("complete answer".into()),
        tools: vec![],
        items: vec![],
    }]));
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "partial".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::ItemCompleted {
            session_id: "thr_a".into(),
            turn_id: "partial".into(),
            item: ItemSummary {
                id: "u".into(),
                kind: "userMessage".into(),
                text: Some("question".into()),
                status: Some("completed".into()),
            },
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "partial".into(),
            item_id: "a".into(),
            delta: "incomplete fragment".into(),
        })
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_b"))
        .await
        .unwrap();
    let before = agent.history_cursors().len();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "partial".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    settle_background(&engine).await;
    assert_eq!(
        agent.history_cursors().len(),
        before + 1,
        "stream fragments are not a complete cached answer"
    );
    let messages = channel.messages.lock().unwrap();
    let view = messages
        .values()
        .find(|view| {
            view.status == agentix_core::ViewStatus::Background
                && view.body.contains("complete answer")
        })
        .unwrap();
    assert!(!view.body.contains("incomplete fragment"));
}

#[tokio::test]
async fn background_partial_cached_answer_marks_missing_history() {
    let agent = Arc::new(FakeAgent::with_history(vec![]));
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::TurnStarted {
            session_id: "thr_a".into(),
            turn_id: "partial".into(),
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::ItemCompleted {
            session_id: "thr_a".into(),
            turn_id: "partial".into(),
            item: ItemSummary {
                id: "u".into(),
                kind: "userMessage".into(),
                text: Some("question".into()),
                status: Some("completed".into()),
            },
        })
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "partial".into(),
            item_id: "a".into(),
            delta: "incomplete fragment".into(),
        })
        .await
        .unwrap();
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_b"))
        .await
        .unwrap();
    let before = agent.history_cursors().len();
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "partial".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    settle_background(&engine).await;
    assert!(agent.history_cursors().len() > before);
    let messages = channel.messages.lock().unwrap();
    let view = messages
        .values()
        .find(|view| {
            view.status == agentix_core::ViewStatus::Background
                && view.body.contains("incomplete fragment")
        })
        .unwrap();
    assert!(
        view.body
            .contains("Additional turn content is unavailable.")
    );
}

#[tokio::test]
async fn opencode_multiple_question_requires_submit_and_respects_custom_false() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(user_input_request(
            "multi",
            &serde_json::json!([
                {"id":"0", "question":"Choose features", "multiple":true, "custom":false,
                 "options":[{"label":"A"},{"label":"B"}]}
            ]),
        )))
        .await
        .unwrap();
    let view = channel.sent().last().unwrap().1.clone();
    assert!(!view.actions.iter().any(|a| a.label == "Other…"));
    click_action(
        &engine,
        "multi-a",
        view.actions
            .iter()
            .find(|a| a.label == "A")
            .unwrap()
            .token
            .clone(),
    )
    .await;
    assert!(agent.interaction_decisions().is_empty());
    let view = channel.updated().last().unwrap().1.clone();
    click_action(
        &engine,
        "multi-b",
        view.actions
            .iter()
            .find(|a| a.label == "B")
            .unwrap()
            .token
            .clone(),
    )
    .await;
    assert!(agent.interaction_decisions().is_empty());
    let view = channel.updated().last().unwrap().1.clone();
    click_action(
        &engine,
        "multi-submit",
        view.actions
            .iter()
            .find(|a| a.label == "Submit")
            .unwrap()
            .token
            .clone(),
    )
    .await;
    assert_eq!(
        agent.interaction_decisions()[0].response,
        serde_json::json!({"answers":{"0":{"answers":["A","B"]}}})
    );
}

#[tokio::test]
async fn opencode_questions_can_be_rejected() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    let mut request = user_input_request(
        "reject-question",
        &serde_json::json!([{"id":"0","question":"Choose","options":[],"custom":true}]),
    );
    request.payload["rejectable"] = serde_json::json!(true);
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(request))
        .await
        .unwrap();
    let view = channel.sent().last().unwrap().1.clone();
    click_action(
        &engine,
        "reject",
        view.actions
            .iter()
            .find(|a| a.label == "Reject")
            .expect("question reject action")
            .token
            .clone(),
    )
    .await;
    assert_eq!(
        agent.interaction_decisions()[0].response,
        serde_json::json!({"decision":"reject"})
    );
    let before = channel.sent().len();
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(user_input_request(
            "next-question",
            &serde_json::json!([{"id":"0","question":"Continue now?","options":[{"label":"Continue"}]}]),
        )))
        .await
        .unwrap();
    assert_eq!(
        channel.sent().len(),
        before + 1,
        "a new question must not resurrect the successfully rejected request"
    );
    let next = channel.sent().last().unwrap().1.clone();
    click_action(
        &engine,
        "answer-after-reject",
        next.actions[0].token.clone(),
    )
    .await;
    assert_eq!(
        agent.interaction_decisions()[1].rpc_id,
        serde_json::json!("next-question")
    );
}

#[tokio::test]
async fn opencode_multiple_question_keeps_custom_and_deselection_before_next_question() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine.handle_agent_event(AgentEvent::InteractionRequested(user_input_request("multi-custom", &serde_json::json!([
        {"id":"0", "question":"Choose features", "multiple":true, "options":[{"label":"A"},{"label":"B"}]},
        {"id":"1", "question":"Choose environment", "custom":false, "options":[{"label":"Test"}]}
    ])))).await.unwrap();
    let first = channel.sent().last().unwrap().1.clone();
    click_action(
        &engine,
        "custom-a",
        first
            .actions
            .iter()
            .find(|a| a.label == "A")
            .unwrap()
            .token
            .clone(),
    )
    .await;
    let selected = channel.updated().last().unwrap().1.clone();
    click_action(
        &engine,
        "custom-deselect",
        selected
            .actions
            .iter()
            .find(|a| a.label == "✓ A")
            .unwrap()
            .token
            .clone(),
    )
    .await;
    let deselected = channel.updated().last().unwrap().1.clone();
    assert!(deselected.actions.iter().any(|a| a.label == "A"));
    click_action(
        &engine,
        "custom-other",
        deselected
            .actions
            .iter()
            .find(|a| a.label == "Other…")
            .unwrap()
            .token
            .clone(),
    )
    .await;
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "Custom feature"))
        .await
        .unwrap();
    assert!(agent.interaction_decisions().is_empty());
    let custom = channel.updated().last().unwrap().1.clone();
    click_action(
        &engine,
        "custom-submit",
        custom
            .actions
            .iter()
            .find(|a| a.label == "Submit")
            .unwrap()
            .token
            .clone(),
    )
    .await;
    assert!(agent.interaction_decisions().is_empty());
    let next = channel.updated().last().unwrap().1.clone();
    assert!(!next.actions.iter().any(|a| a.label == "Submit"));
    click_action(
        &engine,
        "custom-next",
        next.actions
            .iter()
            .find(|a| a.label == "Test")
            .unwrap()
            .token
            .clone(),
    )
    .await;
    assert_eq!(
        agent.interaction_decisions()[0].response,
        serde_json::json!({"answers":{
            "0":{"answers":["Custom feature"]}, "1":{"answers":["Test"]}
        }})
    );
}

#[tokio::test]
async fn opencode_required_multiselect_and_optional_single_constraints() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound_as("chat-a", "owner-42", "/attach thr_a"))
        .await
        .unwrap();
    engine.handle_agent_event(AgentEvent::InteractionRequested(user_input_request("constraints", &serde_json::json!([
        {"id":"required", "question":"Choose", "required":true, "multiple":true, "custom":false, "options":[{"label":"A"}]},
        {"id":"optional", "question":"Optional", "required":false, "options":[{"label":"B"}]}
    ])))).await.unwrap();
    let view = channel.sent().last().unwrap().1.clone();
    assert!(
        !view
            .actions
            .iter()
            .any(|a| a.label == "Submit" && !a.disabled)
    );
    click_action(
        &engine,
        "pick",
        view.actions
            .iter()
            .find(|a| a.label == "A")
            .unwrap()
            .token
            .clone(),
    )
    .await;
    let view = channel.updated().last().unwrap().1.clone();
    click_action(
        &engine,
        "submit",
        view.actions
            .iter()
            .find(|a| a.label == "Submit" && !a.disabled)
            .unwrap()
            .token
            .clone(),
    )
    .await;
    let view = channel.updated().last().unwrap().1.clone();
    click_action(
        &engine,
        "skip",
        view.actions
            .iter()
            .find(|a| a.label == "Skip")
            .unwrap()
            .token
            .clone(),
    )
    .await;
    assert_eq!(
        agent.interaction_decisions()[0].response,
        serde_json::json!({"answers":{"required":{"answers":["A"]},"optional":{"answers":[]}}})
    );
}

#[tokio::test]
async fn telegram_live_turn_recovers_transport_errors_without_duplicate_cards() {
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel {
        streaming_interval: Some(std::time::Duration::ZERO),
        ..FakeChannel::default()
    });
    let engine = Engine::new(
        agent,
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let output = |text: &str| AgentEvent::AgentMessageDelta {
        session_id: "thr_a".into(),
        turn_id: "stable_turn".into(),
        item_id: "answer".into(),
        delta: text.into(),
    };
    engine.handle_agent_event(output("First")).await.unwrap();
    let count = channel.messages.lock().unwrap().len();
    for _ in 0..3 {
        *channel.next_update_failures.lock().unwrap() = 1;
        let _ = engine.handle_agent_event(output(" more")).await;
        assert_eq!(
            channel.messages.lock().unwrap().len(),
            count,
            "an uncertain edit must not duplicate the live transcript"
        );
    }
    *channel.next_update_failures.lock().unwrap() = 1;
    engine
        .handle_agent_event(AgentEvent::TurnCompleted {
            session_id: "thr_a".into(),
            turn_id: "stable_turn".into(),
            status: TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    assert_eq!(channel.messages.lock().unwrap().len(), count);
    let messages = channel.messages.lock().unwrap();
    let final_view = messages
        .values()
        .find(|view| view.body.contains("First more more more"))
        .unwrap();
    assert!(
        final_view
            .subtitle
            .as_deref()
            .unwrap()
            .contains("Completed")
    );
}

#[tokio::test]
async fn live_turn_recovers_a_title_missing_when_attached() {
    let agent = Arc::new(FakeAgent::new());
    agent.sessions.lock().unwrap()[0].name = None;
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    agent.sessions.lock().unwrap()[0].name = Some("Late Codex title".into());
    engine
        .handle_agent_event(AgentEvent::AgentMessageDelta {
            session_id: "thr_a".into(),
            turn_id: "title_turn".into(),
            item_id: "answer".into(),
            delta: "Hello".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        channel.sent().last().unwrap().1.title,
        "Codex · thr_a · Late Codex title"
    );
}

#[tokio::test]
async fn codex_card_title_does_not_wait_for_an_unrelated_backend_listing() {
    use agentix_core::{AgentKind, AgentRegistry};
    let codex = Arc::new(FakeAgent::new());
    let mut other = FakeAgent::new();
    other.stalled_operation = Some("list");
    let registry = AgentRegistry::new(vec![
        (AgentKind::Codex, codex as Arc<dyn AgentAdapter>),
        (AgentKind::Pi, Arc::new(other) as Arc<dyn AgentAdapter>),
    ])
    .unwrap();
    let channel = Arc::new(FakeChannel::default());
    let engine = Engine::new(
        Arc::new(registry),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    tokio::time::timeout(
        std::time::Duration::from_millis(200),
        engine.handle_inbound(inbound("chat-a", "/attach codex:thr_a")),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        channel.sent().last().unwrap().1.title,
        "Codex · thr_a · Parser cleanup"
    );
}

#[tokio::test]
async fn telegram_replacement_restores_from_reopened_database() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("replacement.sqlite");
    let state = SqliteState::open(&path).await.unwrap();
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel {
        streaming_interval: Some(std::time::Duration::ZERO),
        ..FakeChannel::default()
    });
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine
        .handle_inbound(inbound("chat-a", "/attach thr_a"))
        .await
        .unwrap();
    let delta = |text: &str| AgentEvent::AgentMessageDelta {
        session_id: "thr_a".into(),
        turn_id: "replacement".into(),
        item_id: "answer".into(),
        delta: text.into(),
    };
    engine.handle_agent_event(delta("First")).await.unwrap();
    let original = state.list_turn_views().await.unwrap()[0].message.clone();
    *channel.next_update_failures.lock().unwrap() = 1;
    assert!(engine.handle_agent_event(delta(" second")).await.is_err());
    engine.handle_agent_event(delta(" third")).await.unwrap();
    let replacement = state.list_turn_views().await.unwrap()[0].message.clone();
    assert_ne!(replacement, original);
    assert!(!channel.messages.lock().unwrap().contains_key(&original));
    drop(engine);
    drop(state);
    let reopened = SqliteState::open(&path).await.unwrap();
    let restarted = Engine::new(agent, reopened, vec![channel.clone()]);
    restarted.restore_bindings().await.unwrap();
    restarted
        .handle_agent_event(delta(" after restart"))
        .await
        .unwrap();
    let messages = channel.messages.lock().unwrap();
    assert!(!messages.contains_key(&original));
    assert!(
        messages
            .get(&replacement)
            .unwrap()
            .body
            .contains("after restart")
    );
}

#[tokio::test]
async fn session_topics_open_independently_and_follow_exit_and_resume() {
    let state = SqliteState::in_memory().await.unwrap();
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..Default::default()
    });
    let agent = Arc::new(FakeAgent::new());
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    let chat = ConversationRef::new(ChannelKind::Slack, "T:C");
    for (index, session) in ["thr_a", "thr_b"].into_iter().enumerate() {
        engine
            .handle_inbound(InboundEnvelope::text(
                format!("picker-{index}"),
                chat.clone(),
                "owner",
                "/sessions",
            ))
            .await
            .unwrap();
        let actions = channel.sent().last().unwrap().1.actions.clone();
        let id = SessionId::new(session);
        engine
            .handle_inbound(InboundEnvelope::action(
                format!("open-{session}"),
                chat.clone(),
                "owner",
                &actions[index].token,
            ))
            .await
            .unwrap();
        let root = state.session_topic(&chat, &id).await.unwrap().unwrap();
        let expected_title = ["Parser cleanup", "Daemon startup"][index];
        assert!(channel.sent().iter().any(|(dest, view)| dest == &chat
            && view.body.contains("Topic reference:")
            && view.title == expected_title));
        let topic = chat.with_topic_root(&root);
        assert_eq!(state.current_session(&topic).await.unwrap(), None);
        engine
            .handle_inbound(InboundEnvelope::text(
                format!("prompt-{session}"),
                topic.clone(),
                "owner",
                format!("prompt for {session}"),
            ))
            .await
            .unwrap();
        assert_eq!(state.current_session(&topic).await.unwrap(), Some(id));
        assert!(
            agent
                .calls()
                .contains(&format!("start:{session}:prompt for {session}"))
        );
    }
    assert_eq!(state.list_bindings().await.unwrap().len(), 2);
    let root = state
        .session_topic(&chat, &SessionId::new("thr_a"))
        .await
        .unwrap()
        .unwrap();
    let root_message = MessageRef::new(chat.clone(), &root);
    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    assert!(state.topic_exited(&chat, &root).await.unwrap());
    assert_eq!(
        channel.messages.lock().unwrap()[&root_message].title,
        "Parser cleanup"
    );
    engine
        .handle_agent_event(AgentEvent::SessionResumed {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    assert!(!state.topic_exited(&chat, &root).await.unwrap());
    assert_eq!(
        channel.messages.lock().unwrap()[&root_message].title,
        "Parser cleanup"
    );
}

#[tokio::test]
async fn stale_session_listing_does_not_supersede_a_newer_title_notification() {
    let channel = Arc::new(FakeChannel::default());
    let agent = Arc::new(FakeAgent::new());
    let engine = Engine::new(
        agent.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel.clone()],
    );
    let entered = tokio_util::sync::CancellationToken::new();
    let release = tokio_util::sync::CancellationToken::new();
    *agent.next_list_gate.lock().unwrap() = Some((entered.clone(), release.clone()));

    let listing = async {
        engine
            .handle_inbound(inbound("title-race", "/sessions"))
            .await
            .unwrap();
    };
    let event = async {
        entered.cancelled().await;
        engine
            .handle_agent_event(AgentEvent::SessionTitleChanged {
                session_id: "thr_a".into(),
                title: "New authoritative name".into(),
            })
            .await
            .unwrap();
        release.cancel();
    };
    tokio::join!(listing, event);
    assert!(
        channel
            .sent()
            .iter()
            .any(|(_, view)| view.title.contains("New authoritative name"))
    );
}

async fn await_root_title(
    state: &SqliteState,
    session: &SessionId,
    channel: &FakeChannel,
    message: &MessageRef,
    expected: &str,
) -> (OutboundView, agentix_storage::StoredSessionTopic) {
    // Wait for the acknowledgement to be persisted as well as applied remotely.
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let roots = state.session_topics_for_session(session).await.unwrap();
            if let [topic] = roots.as_slice()
                && topic.rendered_title.as_deref() == Some(expected)
            {
                let view = channel.messages.lock().unwrap()[message].clone();
                assert_eq!(view.title, expected);
                return (view, topic.clone());
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the existing root must use the discovered session name")
}

#[tokio::test]
async fn session_topic_titles_follow_rename_events_after_backend_reload() {
    let state = SqliteState::in_memory().await.unwrap();
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Feishu),
        ..Default::default()
    });
    let session = SessionId::new("thr_a");
    let parent = ConversationRef::new(ChannelKind::Feishu, "oc_group");
    let original = OutboundView::text("Codex · thr_a · Original title", "Original body");
    let message = channel.send(&parent, &original).await.unwrap();
    state
        .save_session_topic(&parent, &session, &message.message_id)
        .await
        .unwrap();
    let topic = &state.session_topics_for_session(&session).await.unwrap()[0];
    state
        .mark_topic_rendered(topic, &session, &original.title, &original.body)
        .await
        .unwrap();

    let backend = Arc::new(FakeAgent::new());
    let previous_backend = Arc::downgrade(&backend);
    let engine = Engine::new(backend, state.clone(), vec![channel.clone()]);
    let replacement = Arc::new(agentix_core::DeferredAgent::new(
        "Replacement",
        String::new(),
        std::future::pending,
    ));
    let mut reloaded = Engine::new(replacement, state.clone(), vec![channel.clone()]);
    reloaded.inherit_runtime(&engine);
    drop(engine);
    assert!(
        previous_backend.upgrade().is_none(),
        "topic titles must release the previous backend"
    );

    reloaded
        .handle_agent_event(AgentEvent::SessionTitleChanged {
            session_id: session.to_string(),
            title: "Updated title".into(),
        })
        .await
        .unwrap();
    let (view, _) = await_root_title(&state, &session, &channel, &message, "Updated title").await;
    assert_eq!(view.body, original.body);
}

#[tokio::test]
async fn startup_reconciles_titles_for_offline_and_unbound_saved_topics() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("saved-topics.sqlite");
    let state = SqliteState::open(&path).await.unwrap();
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Feishu),
        ..FakeChannel::default()
    });
    let parent = ConversationRef::new(ChannelKind::Feishu, "oc_group");
    let offline = SessionId::new("thr_a");
    let unbound = SessionId::new("thr_b");
    let mut messages = Vec::new();
    for session in [&offline, &unbound] {
        let root = channel
            .send(
                &parent,
                &OutboundView::text("Temporary title", "Original body"),
            )
            .await
            .unwrap();
        state
            .save_session_topic(&parent, session, &root.message_id)
            .await
            .unwrap();
        let topic = state.session_topics_for_session(session).await.unwrap();
        assert!(
            state
                .mark_topic_rendered(&topic[0], session, "Temporary title", "Original body")
                .await
                .unwrap()
        );
        messages.push(root);
    }
    let offline_topic = parent.with_topic_root(&messages[0].message_id);
    state.attach(&offline_topic, &offline).await.unwrap();
    agent
        .unavailable_attachments
        .lock()
        .unwrap()
        .push(offline.clone());
    drop(state);

    let state = SqliteState::open(&path).await.unwrap();
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    assert_eq!(engine.restore_bindings().await.unwrap(), 1);
    for (session, message, title) in [
        (&offline, &messages[0], "Parser cleanup"),
        (&unbound, &messages[1], "Daemon startup"),
    ] {
        let (view, topic) = await_root_title(&state, session, &channel, message, title).await;
        assert_eq!(view.body, "Original body");
        assert_eq!(topic.root, message.message_id);
    }
    assert_eq!(
        state.list_bindings().await.unwrap(),
        vec![(offline_topic, offline)]
    );
}

#[tokio::test]
async fn session_topic_root_reconciles_a_late_title_on_the_original_message() {
    let state = SqliteState::in_memory().await.unwrap();
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..Default::default()
    });
    let agent = Arc::new(FakeAgent::new());
    let session = SessionId::new("thr_a");
    {
        let mut sessions = agent.sessions.lock().unwrap();
        let summary = sessions.iter_mut().find(|s| s.id == session).unwrap();
        summary.name = None;
        summary.preview = Some("Provisional preview".into());
    }
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    let parent = ConversationRef::new(ChannelKind::Slack, "T:C");
    let list = |event| InboundEnvelope::text(event, parent.clone(), "owner", "/sessions");
    engine.handle_inbound(list("picker")).await.unwrap();
    let action = channel.sent().last().unwrap().1.actions[0].token.clone();
    engine
        .handle_inbound(InboundEnvelope::action(
            "create",
            parent.clone(),
            "owner",
            action,
        ))
        .await
        .unwrap();
    let root = state
        .session_topic(&parent, &session)
        .await
        .unwrap()
        .unwrap();
    let message = MessageRef::new(parent.clone(), &root);
    let initial = channel.messages.lock().unwrap()[&message].clone();
    assert_eq!(initial.title, "Provisional preview");
    agent
        .sessions
        .lock()
        .unwrap()
        .iter_mut()
        .find(|summary| summary.id == session)
        .unwrap()
        .name = Some("Canonical name".into());
    *channel.next_update_failures.lock().unwrap() = 1;
    engine.handle_inbound(list("title-acquired")).await.unwrap();
    let canonical = "Canonical name";
    assert_eq!(
        await_root_title(&state, &session, &channel, &message, canonical)
            .await
            .0
            .body,
        initial.body
    );
    assert_eq!(*channel.next_update_failures.lock().unwrap(), 0);

    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: session.to_string(),
        })
        .await
        .unwrap();
    assert_eq!(channel.messages.lock().unwrap()[&message].title, canonical);
    assert_eq!(
        channel.messages.lock().unwrap()[&message].body,
        "Session exited"
    );
    engine
        .handle_agent_event(AgentEvent::SessionTitleChanged {
            session_id: session.to_string(),
            title: "Canonical name after exit".into(),
        })
        .await
        .unwrap();
    let (updated, stored) = await_root_title(
        &state,
        &session,
        &channel,
        &message,
        "Canonical name after exit",
    )
    .await;
    assert_eq!(updated.body, "Session exited");
    assert_eq!(stored.root, root);
    assert!(stored.exited);
    assert_eq!(
        channel
            .messages
            .lock()
            .unwrap()
            .iter()
            .filter(|(message, view)| {
                message.conversation == parent
                    && (view.body == initial.body || view.body == "Session exited")
            })
            .count(),
        1,
        "title updates must never publish a replacement topic"
    );
}

#[tokio::test]
async fn new_session_relocates_the_topic_and_drains_queued_input_once() {
    let state = SqliteState::in_memory().await.unwrap();
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..Default::default()
    });
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel]);
    let parent = ConversationRef::new(ChannelKind::Slack, "T:C");
    let old = parent.with_topic_root("old");
    state
        .save_session_topic(&parent, &SessionId::new("thr_a"), "old")
        .await
        .unwrap();
    engine
        .handle_inbound(InboundEnvelope::text(
            "create",
            old.clone(),
            "owner",
            "/new",
        ))
        .await
        .unwrap();
    engine
        .handle_inbound(InboundEnvelope::text(
            "queued",
            old.clone(),
            "owner",
            "first",
        ))
        .await
        .unwrap();
    engine
        .handle_agent_event(AgentEvent::SessionReplaced {
            session_id: "thr_a".into(),
            replacement_session_id: "thr_b".into(),
            client_id: "host".into(),
        })
        .await
        .unwrap();
    let root = state
        .session_topic(&parent, &SessionId::new("thr_b"))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(root, "old");
    assert_eq!(state.current_session(&old).await.unwrap(), None);
    assert_eq!(
        state
            .current_session(&parent.with_topic_root(&root))
            .await
            .unwrap(),
        Some(SessionId::new("thr_b"))
    );
    assert_eq!(
        agent
            .calls()
            .iter()
            .filter(|c| c.as_str() == "start:thr_b:first")
            .count(),
        1
    );
}

#[tokio::test]
async fn topic_input_from_another_chat_requires_explicit_takeover() {
    let state = SqliteState::in_memory().await.unwrap();
    let agent = Arc::new(FakeAgent::new());
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..Default::default()
    });
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    let session = SessionId::new("thr_a");
    let first = ConversationRef::new(ChannelKind::Slack, "T:C");
    let second = ConversationRef::new(ChannelKind::Slack, "T:D");
    for chat in [&first, &second] {
        state
            .save_session_topic(chat, &session, "root")
            .await
            .unwrap();
    }
    let first = first.with_topic_root("root");
    let second = second.with_topic_root("root");
    engine
        .handle_inbound(InboundEnvelope::text(
            "claim",
            first.clone(),
            "owner",
            "/history",
        ))
        .await
        .unwrap();
    let mut request = user_input_request("transfer", &serde_json::json!([]));
    request.kind = InteractionKind::CommandApproval;
    request.session_id = "thr_a".into();
    request.title = "Approve transfer test".into();
    request.available_decisions = vec!["accept".into(), "decline".into()];
    engine
        .handle_agent_event(AgentEvent::InteractionRequested(request))
        .await
        .unwrap();
    let old_approval = channel.sent().last().unwrap().1.actions[0].token.clone();
    engine
        .handle_inbound(InboundEnvelope::text(
            "conflict",
            second.clone(),
            "owner",
            "private prompt",
        ))
        .await
        .unwrap();
    assert_eq!(
        state.current_session(&first).await.unwrap(),
        Some(session.clone())
    );
    let button = channel.sent().last().unwrap().1.actions[0].clone();
    assert_eq!(button.label, "Take control");
    assert!(
        !agent
            .calls()
            .iter()
            .any(|call| call.contains("private prompt"))
    );
    engine
        .handle_inbound(InboundEnvelope::action(
            "take",
            second.clone(),
            "owner",
            button.token,
        ))
        .await
        .unwrap();
    assert_eq!(state.current_session(&second).await.unwrap(), Some(session));
    assert_eq!(state.current_session(&first).await.unwrap(), None);
    assert!(!channel.sent().iter().any(|(chat, view)| chat == &first
        && view.body == "This session was attached from another IM conversation."));
    assert!(matches!(
        engine
            .handle_inbound(InboundEnvelope::action(
                "old-approval",
                first,
                "owner",
                old_approval
            ))
            .await,
        Err(EngineError::InvalidAction)
    ));
    assert!(channel.sent().iter().any(|(chat, view)| chat == &second
        && view.title.contains("Approve transfer test")
        && !view.actions.is_empty()));
}

#[tokio::test]
async fn background_approval_and_concurrent_pickers_share_one_session_topic() {
    let state = SqliteState::in_memory().await.unwrap();
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..Default::default()
    });
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        state.clone(),
        vec![channel.clone()],
    );
    let chat = ConversationRef::new(ChannelKind::Slack, "T:C");
    let mut tokens = Vec::new();
    for i in 0..2 {
        engine
            .handle_inbound(InboundEnvelope::text(
                format!("picker-{i}"),
                chat.clone(),
                "owner",
                "/sessions",
            ))
            .await
            .unwrap();
        tokens.push(channel.sent().last().unwrap().1.actions[0].token.clone());
    }
    let open = |i: usize| {
        engine.handle_inbound(InboundEnvelope::action(
            format!("open-{i}"),
            chat.clone(),
            "owner",
            tokens[i].clone(),
        ))
    };
    let request = InteractionRequest {
        rpc_id: serde_json::json!("background-approval"),
        method: "item/commandExecution/requestApproval".into(),
        session_id: "thr_a".into(),
        turn_id: "turn-1".into(),
        item_id: None,
        kind: InteractionKind::CommandApproval,
        title: "Run command?".into(),
        detail: "cargo test".into(),
        available_decisions: vec!["accept".into(), "decline".into()],
        payload: serde_json::json!({}),
        auto_resolution_ms: None,
    };
    let (first, second, approval) = tokio::join!(
        open(0),
        open(1),
        engine.handle_agent_event(AgentEvent::InteractionRequested(request))
    );
    first.unwrap();
    second.unwrap();
    approval.unwrap();
    let sent = channel.sent();
    assert_eq!(
        sent.iter()
            .filter(|(dest, v)| dest == &chat && v.body.contains("Topic reference:"))
            .count(),
        1
    );
    let root = state
        .session_topic(&chat, &SessionId::new("thr_a"))
        .await
        .unwrap()
        .unwrap();
    let topic = chat.with_topic_root(&root);
    let review = sent
        .iter()
        .filter(|(dest, _)| dest == &topic)
        .flat_map(|(_, v)| &v.actions)
        .find(|button| button.label == "Review request")
        .expect("background approval should offer review inside its topic");
    assert!(state.current_session(&topic).await.unwrap().is_none());
    engine
        .handle_inbound(InboundEnvelope::action(
            "review",
            topic.clone(),
            "owner",
            review.token.clone(),
        ))
        .await
        .unwrap();
    assert!(
        channel.sent().iter().any(|(dest, v)| dest == &topic
            && v.body.contains("cargo test")
            && !v.actions.is_empty())
    );
}

#[tokio::test]
async fn restored_slack_thread_is_reused_and_legacy_chat_moves_on_first_output() {
    let state = SqliteState::in_memory().await.unwrap();
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..Default::default()
    });
    let agent = Arc::new(FakeAgent::new());
    let parent = ConversationRef::new(ChannelKind::Slack, "T:C");
    let legacy_thread = parent.with_topic_root("123.000001");
    let a = SessionId::new("thr_a");
    let b = SessionId::new("thr_b");
    for (chat, session) in [(&legacy_thread, &a), (&parent, &b)] {
        state.attach(chat, session).await.unwrap();
        state.save_conversation_owner(chat, "owner").await.unwrap();
    }
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    engine.restore_bindings_deferred().await.unwrap();
    assert_eq!(
        state.session_topic(&parent, &a).await.unwrap().as_deref(),
        Some("123.000001")
    );
    assert!(state.session_topic(&parent, &b).await.unwrap().is_none());
    for session in [&a, &b] {
        engine
            .handle_agent_event(AgentEvent::TurnStarted {
                session_id: session.to_string(),
                turn_id: format!("turn-{session}"),
            })
            .await
            .unwrap();
        engine
            .handle_agent_event(AgentEvent::AgentMessageDelta {
                session_id: session.to_string(),
                turn_id: format!("turn-{session}"),
                item_id: "answer".into(),
                delta: format!("Output from {session}"),
            })
            .await
            .unwrap();
    }
    let root = state.session_topic(&parent, &b).await.unwrap().unwrap();
    let b_topic = parent.with_topic_root(&root);
    assert_ne!(b_topic, legacy_thread);
    assert_eq!(state.current_session(&parent).await.unwrap(), None);
    assert!(!channel.sent().iter().any(|(chat, view)| chat == &parent
        && view.body == "This session was attached from another IM conversation."));
    let views = state.list_turn_views().await.unwrap();
    for (session, topic) in [(&a, &legacy_thread), (&b, &b_topic)] {
        assert!(
            views
                .iter()
                .any(|v| &v.session_id == session && &v.message.conversation == topic)
        );
    }
    engine
        .handle_inbound(InboundEnvelope::text("stop-b", b_topic, "owner", "/stop"))
        .await
        .unwrap();
    assert!(agent.calls().contains(&"stop:thr_b:turn-thr_b".to_string()));
    assert!(
        !agent
            .calls()
            .iter()
            .any(|call| call.starts_with("stop:thr_a:"))
    );
}

#[tokio::test]
async fn session_topic_completes_and_replays_on_the_original_named_card() {
    for (kind, chat_id) in [
        (ChannelKind::Feishu, "oc_chat"),
        (ChannelKind::Slack, "T:C"),
    ] {
        let parent = ConversationRef::new(kind, chat_id);
        let topic = parent.with_topic_root("root");
        let state = SqliteState::in_memory().await.unwrap();
        let channel = Arc::new(FakeChannel {
            topic_channel: Some(kind),
            ..Default::default()
        });
        let engine = Engine::new(
            Arc::new(FakeAgent::new()),
            state.clone(),
            vec![channel.clone()],
        );
        state
            .save_session_topic(&parent, &SessionId::new("thr_a"), "root")
            .await
            .unwrap();
        engine
            .handle_inbound(InboundEnvelope::text(
                "claim",
                topic.clone(),
                "owner",
                "/history",
            ))
            .await
            .unwrap();
        assert_eq!(channel.sent().last().unwrap().1.title, "Parser cleanup");
        engine
            .handle_agent_event(AgentEvent::AgentMessageDelta {
                session_id: "thr_a".into(),
                turn_id: "turn_one".into(),
                item_id: "response".into(),
                delta: "hello".into(),
            })
            .await
            .unwrap();
        let original = state
            .list_turn_views()
            .await
            .unwrap()
            .into_iter()
            .find(|v| v.turn_id == "turn_one")
            .unwrap()
            .message;
        assert_eq!(
            channel.messages.lock().unwrap()[&original].title,
            "Parser cleanup"
        );
        *channel.next_update_failures.lock().unwrap() = 1;
        for _ in 0..2 {
            engine
                .handle_agent_event(AgentEvent::TurnCompleted {
                    session_id: "thr_a".into(),
                    turn_id: "turn_one".into(),
                    status: TurnStatus::Completed,
                    error: None,
                })
                .await
                .unwrap();
        }
        let cards: Vec<_> = channel
            .messages
            .lock()
            .unwrap()
            .iter()
            .filter(|(message, v)| {
                message.conversation == topic
                    && v.subtitle
                        .as_deref()
                        .is_some_and(|s| s.starts_with("Turn turn_one"))
            })
            .map(|(message, _)| message.clone())
            .collect();
        assert_eq!(
            cards.len(),
            1,
            "stream and completion must share one message in {kind}"
        );
        assert_eq!(cards[0], original);
        let updates = channel.updated();
        let (message, view) = updates.last().unwrap();
        assert_eq!(message, &original);
        assert_eq!(view.title, "Parser cleanup");
        assert_eq!(view.status, agentix_core::ViewStatus::Success);
        assert!(view.body.contains("hello"));
    }
}
