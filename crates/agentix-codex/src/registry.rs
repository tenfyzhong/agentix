use crate::{ServerMessage, decode_server_frame};
use agentix_domain::AgentEvent;
mod content;
#[cfg(unix)]
mod mirror;
#[cfg(all(test, unix))]
mod mirror_tests;
mod questions;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch};

const TITLE_NOTIFICATION: &str = "thread/name/updated";
const MAX_TITLE_REPLAY_BYTES: usize = 4096;

/// A live transport connection. PID is absent when the OS cannot establish it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClientBinding {
    pub connection_id: u64,
    pub client_id: String,
    pub pid: Option<u32>,
    pub client_name: Option<String>,
    pub sessions: Vec<String>,
}

impl ClientBinding {
    fn for_connection(connection_id: u64, connection: &Connection) -> Self {
        Self {
            connection_id,
            client_id: connection.client_id.clone(),
            pid: connection.pid,
            client_name: connection.client_name.clone(),
            sessions: connection.sessions.iter().cloned().collect(),
        }
    }

    pub(crate) fn verified_pid(&self) -> Option<u32> {
        let pid = self.pid?;
        (process_identity(Some(pid)).as_deref() == Some(&self.client_id)).then_some(pid)
    }
}

#[derive(Default)]
struct Connection {
    client_id: String,
    previous: Option<(String, Instant)>,
    fresh: Option<(String, Instant)>,
    pid: Option<u32>,
    client_name: Option<String>,
    sessions: BTreeSet<String>,
    switch_revision: u64,
    requested_switch: Option<(String, Instant, u64)>,
    pending: HashMap<String, PendingRequest>,
    proxy_requests: HashMap<Value, agentix_metrics::Guard>,
    question_inputs: HashMap<String, Vec<questions::SubmittedAnswers>>,
}

struct PendingRequest {
    method: String,
    thread: Option<String>,
    switch: Option<(String, Instant, u64)>,
}

#[derive(Default)]
struct State {
    questions: HashMap<String, questions::PendingQuestion>,
    resolved_questions: std::collections::VecDeque<String>,
    content_sequence: u64,
    content_versions: HashMap<String, (u64, u64)>,
    next_id: u64,
    sequence: u64,
    lifecycle: std::collections::VecDeque<(u64, AgentEvent)>,
    connections: BTreeMap<u64, Connection>,
}

impl State {
    fn publish(&mut self, event: AgentEvent) {
        self.sequence += 1;
        self.lifecycle.push_back((self.sequence, event));
        while self.lifecycle.len() > 1024 {
            self.lifecycle.pop_front();
        }
    }
}

/// Connection-owned registrations; neither cwd nor loaded threads imply ownership.
#[derive(Clone)]
pub struct ClientRegistry {
    state: Arc<Mutex<State>>,
    changed: watch::Sender<u64>,
    content_changed: watch::Sender<u64>,
    background_changed: watch::Sender<u64>,
    prompts: broadcast::Sender<AgentEvent>,
    #[cfg(unix)]
    epoch: Arc<std::sync::OnceLock<String>>,
    #[cfg(unix)]
    follower: Option<Arc<mirror::Follower>>,
}

impl Default for ClientRegistry {
    fn default() -> Self {
        Self {
            state: Arc::default(),
            changed: watch::channel(0).0,
            content_changed: watch::channel(0).0,
            background_changed: watch::channel(0).0,
            prompts: broadcast::channel(64).0,
            #[cfg(unix)]
            epoch: Arc::default(),
            #[cfg(unix)]
            follower: None,
        }
    }
}

#[derive(Deserialize)]
struct FrameHeader<'a> {
    #[serde(borrow)]
    method: Option<std::borrow::Cow<'a, str>>,
    id: Option<Value>,
    error: Option<serde::de::IgnoredAny>,
}

// Notifications normally begin with method. A read-only observer can stop as
// soon as that field proves no lifecycle response is possible. Anything that
// could mutate ownership still goes through complete JSON validation below.
fn leading_method(text: &str) -> Option<String> {
    let object = text.trim_start().strip_prefix('{')?;
    let mut keys = serde_json::Deserializer::from_str(object).into_iter::<String>();
    if keys.next()?.ok()? != "method" {
        return None;
    }
    let value = object[keys.byte_offset()..]
        .trim_start()
        .strip_prefix(':')?;
    serde_json::Deserializer::from_str(value)
        .into_iter::<String>()
        .next()?
        .ok()
}

impl ClientRegistry {
    /// Return whether the registry is populated by an independent proxy.
    #[must_use]
    pub fn is_mirror(&self) -> bool {
        #[cfg(unix)]
        {
            self.follower.is_some()
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// A missing mirror stream is temporary and provides no evidence of CLI exit.
    #[must_use]
    pub fn mirror_is_ready(&self) -> bool {
        #[cfg(unix)]
        {
            self.follower_is_ready()
        }
        #[cfg(not(unix))]
        {
            true
        }
    }

    /// Arm or clear a switch on its owning registry before operating the pane.
    pub async fn request_switch(&self, session: &str, client_id: &str, pending: bool) -> bool {
        #[cfg(unix)]
        if self.is_mirror() {
            return self
                .request_remote_switch(session, client_id, pending)
                .await;
        }
        self.set_requested_switch(session, client_id, pending)
    }

    pub(crate) async fn complete_question_on_source(&self, id: &Value) {
        #[cfg(unix)]
        if self.is_mirror() {
            self.complete_remote_question(id).await;
        }
        self.complete_question(id);
    }

    /// Record only a verified original-client request. A start already in
    /// flight, another connection, a fork, or a helper thread cannot match it.
    #[must_use]
    pub fn set_requested_switch(&self, session: &str, client_id: &str, pending: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        let owners = state
            .connections
            .values()
            .filter(|c| {
                c.sessions.contains(session)
                    || c.requested_switch
                        .as_ref()
                        .is_some_and(|(old, ..)| old == session)
            })
            .count();
        if owners != 1 {
            return false;
        }
        let Some(c) = state.connections.values_mut().find(|c| {
            c.client_id == client_id
                && (c.sessions.contains(session)
                    || c.requested_switch
                        .as_ref()
                        .is_some_and(|(old, ..)| old == session))
        }) else {
            return false;
        };
        c.switch_revision = c.switch_revision.wrapping_add(1);
        c.requested_switch = pending.then(|| (session.into(), Instant::now(), c.switch_revision));
        true
    }

    /// Observe lifecycle requests without allocating unrelated payloads.
    pub fn client_frame(&self, connection: u64, text: &str) {
        let Ok(header) = serde_json::from_str::<FrameHeader<'_>>(text) else {
            return;
        };
        if header.method.is_some()
            && let Some(id) = header.id.as_ref()
        {
            self.proxy_request(connection, id, None);
        }
        if header.method.is_none() {
            self.observe_question_answer(connection, text);
        }
        if matches!(header.method.as_deref(), Some("turn/start" | "turn/steer"))
            && let Ok(message) = serde_json::from_str(text)
        {
            self.observe_async_question_input(connection, &message);
        }
        if matches!(
            header.method.as_deref(),
            Some(
                "initialize"
                    | "thread/start"
                    | "thread/resume"
                    | "thread/fork"
                    | "thread/unsubscribe"
            )
        ) && let Ok(message) = serde_json::from_str(text)
        {
            self.client_message(connection, &message);
        }
    }

    /// Observe lifecycle and routing metadata without retaining content payloads.
    pub fn server_frame(&self, connection: u64, text: &str) {
        if let Some(method) = leading_method(text) {
            self.observe_notification_frame(connection, &method, text);
            return;
        }
        let Ok(header) = serde_json::from_str::<FrameHeader<'_>>(text) else {
            return;
        };
        if let Some(method) = header.method {
            self.observe_notification_frame(connection, &method, text);
            return;
        }
        let Some(id) = header.id else { return };
        self.proxy_request(connection, &id, Some(header.error.is_some()));
        let tracked = self
            .state
            .lock()
            .unwrap()
            .connections
            .get(&connection)
            .is_some_and(|c| {
                c.pending.contains_key(&id.to_string())
                    || c.question_inputs.contains_key(&id.to_string())
            });
        if tracked && let Ok(message) = serde_json::from_str(text) {
            self.observe_async_question_acceptance(connection, &message);
            self.server_message(connection, &message);
        }
    }

    /// Large messages carry validated lifecycle metadata only. Never replay
    /// truncated interactive requests or answers; content hints wake recovery.
    pub(crate) fn projected_frame(&self, connection: u64, text: &str, from_client: bool) {
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return;
        };
        if from_client && value["method"].is_string() {
            self.proxy_request(connection, &value["id"], None);
        } else if !from_client && value.get("method").is_none() {
            self.proxy_request(connection, &value["id"], Some(!value["error"].is_null()));
        }
        if from_client {
            if value.get("method").is_none() {
                self.observe_question_answer(connection, text);
            }
            if matches!(
                value["method"].as_str(),
                Some(
                    "initialize"
                        | "thread/start"
                        | "thread/resume"
                        | "thread/fork"
                        | "thread/unsubscribe"
                )
            ) {
                self.client_message(connection, &value);
            }
        } else if value["method"] == TITLE_NOTIFICATION {
            self.observe_title_update(connection, &value);
        } else if let Some(method) = value["method"].as_str() {
            self.observe_content_frame(connection, method, text);
        } else {
            self.observe_async_question_acceptance(connection, &value);
            self.server_message(connection, &value);
        }
    }

    // Observe RPCs independently of lifecycle tracking. Bound both the number and
    // size of retained IDs. Disconnect drops outstanding guards as cancelled.
    fn proxy_request(&self, connection: u64, id: &Value, response_error: Option<bool>) {
        use agentix_metrics::{Operation, Outcome};
        let metrics = agentix_metrics::global();
        if !metrics.enabled() || !(id.is_number() || id.as_str().is_some_and(|s| s.len() <= 256)) {
            return;
        }
        let mut state = self.state.lock().unwrap();
        let Some(peer) = state.connections.get_mut(&connection) else {
            return;
        };
        let requests = &mut peer.proxy_requests;
        if let Some(error) = response_error {
            if let Some(guard) = requests.remove(id) {
                guard.finish(if error {
                    Outcome::Error
                } else {
                    Outcome::Success
                });
            }
        } else if requests.len() < 256 {
            requests.insert(id.clone(), metrics.start(Operation::CodexProxyRpc));
        }
    }

    fn observe_notification_frame(&self, connection: u64, method: &str, text: &str) {
        if method == TITLE_NOTIFICATION {
            if let Ok(message) = serde_json::from_str(text) {
                self.observe_title_update(connection, &message);
            }
            return;
        }
        self.observe_question_frame(connection, method, text);
        self.observe_content_frame(connection, method, text);
    }

    fn observe_title_update(&self, connection: u64, message: &Value) {
        let Ok(ServerMessage::Event(AgentEvent::SessionTitleChanged { session_id, title })) =
            decode_server_frame(message)
        else {
            return;
        };
        if title.len() > MAX_TITLE_REPLAY_BYTES {
            return;
        }
        let mut state = self.state.lock().unwrap();
        if !state
            .connections
            .get(&connection)
            .is_some_and(|client| client.sessions.contains(&session_id))
        {
            return;
        }
        // Keep only the latest title for each session in the bounded journal.
        // Several clients may observe the exact same upstream notification.
        let previous = state.lifecycle.iter().position(|(_, event)| match event {
            AgentEvent::SessionTitleChanged {
                session_id: previous,
                ..
            } => previous == &session_id,
            _ => false,
        });
        let event = AgentEvent::SessionTitleChanged { session_id, title };
        if let Some(index) = previous {
            if state.lifecycle[index].1 == event {
                return;
            }
            state.lifecycle.remove(index);
        }
        state.publish(event);
        drop(state);
        self.wake();
    }

    fn observe_content_frame(&self, connection: u64, method: &str, text: &str) {
        if !(method.starts_with("item/")
            || method.starts_with("turn/")
            || method.starts_with("thread/status/"))
        {
            return;
        }
        if self
            .state
            .lock()
            .unwrap()
            .connections
            .get(&connection)
            .is_none_or(|c| c.sessions.is_empty())
        {
            return;
        }
        let Some(session) = content::session_hint(text) else {
            return;
        };
        let background = matches!(method, "turn/started" | "turn/completed");
        let mut state = self.state.lock().unwrap();
        if !state
            .connections
            .get(&connection)
            .is_some_and(|c| c.sessions.contains(&session))
        {
            return;
        }
        state.content_sequence = state.content_sequence.wrapping_add(1);
        let sequence = state.content_sequence;
        let versions = state.content_versions.entry(session.clone()).or_default();
        versions.0 = sequence;
        if background {
            versions.1 = sequence;
        }
        drop(state);
        self.content_changed.send_replace(sequence);
        if background {
            self.background_changed.send_replace(sequence);
        } else if method == "item/completed" && text.contains("\"userMessage\"") {
            // A completed input can precede its history entry. Forward only a
            // fully decoded item from the registered thread, never a replay.
            if let Ok(frame) = serde_json::from_str(text)
                && let Ok(ServerMessage::Event(AgentEvent::ItemCompleted {
                    session_id,
                    turn_id,
                    item,
                })) = decode_server_frame(&frame)
                && session_id == session
                && item.kind == "userMessage"
                && let Some(text) = item.text.filter(|text| !text.trim().is_empty())
            {
                let _ = self.prompts.send(AgentEvent::UserMessage {
                    session_id,
                    turn_id,
                    item_id: item.id,
                    text,
                });
            }
        }
    }

    pub(crate) fn subscribe_prompts(&self) -> broadcast::Receiver<AgentEvent> {
        self.prompts.subscribe()
    }

    pub(crate) fn subscribe_content(&self) -> watch::Receiver<u64> {
        self.content_changed.subscribe()
    }

    pub(crate) fn subscribe_background(&self) -> watch::Receiver<u64> {
        self.background_changed.subscribe()
    }

    pub(crate) fn content_versions(&self) -> HashMap<String, (u64, u64)> {
        self.state.lock().unwrap().content_versions.clone()
    }

    pub(crate) fn wake(&self) {
        self.changed
            .send_modify(|version| *version = version.wrapping_add(1));
    }

    pub(crate) fn replacement_timeout(&self) -> Option<Duration> {
        self.state
            .lock()
            .unwrap()
            .connections
            .values()
            .filter_map(|c| c.previous.as_ref())
            .filter_map(|(_, when)| Duration::from_mins(2).checked_sub(when.elapsed()))
            .min()
    }

    #[must_use]
    pub fn session_terminals(
        &self,
        panes: &HashMap<u32, agentix_domain::TerminalLocation>,
    ) -> HashMap<String, agentix_domain::TerminalLocation> {
        let clients = self.snapshot();
        let mut owners = HashMap::new();
        for client in &clients {
            for session in &client.sessions {
                owners
                    .entry(session.clone())
                    .and_modify(|owner| *owner = None)
                    .or_insert(Some(client));
            }
        }
        let mut verified_panes = HashMap::new();
        owners
            .into_iter()
            .filter_map(|(session, owner)| {
                let client = owner?;
                let pane = verified_panes
                    .entry(client.connection_id)
                    .or_insert_with(|| {
                        let pane = panes.get(&client.pid?)?;
                        client.verified_pid()?;
                        Some(pane)
                    });
                pane.map(|pane| (session, pane.clone()))
            })
            .collect()
    }

    pub(crate) fn unique_owner(&self, session: &str) -> Option<ClientBinding> {
        let mut owners = self
            .snapshot()
            .into_iter()
            .filter(|client| client.sessions.iter().any(|id| id == session));
        let owner = owners.next()?;
        owners.next().is_none().then_some(owner)
    }

    #[must_use]
    pub fn connect(&self, pid: Option<u32>) -> u64 {
        let mut state = self.state.lock().unwrap();
        state.next_id += 1;
        let id = state.next_id;
        let client_id = process_identity(pid)
            .unwrap_or_else(|| format!("connection:{}:{id}", std::process::id()));
        state.connections.insert(
            id,
            Connection {
                client_id,
                pid,
                ..Connection::default()
            },
        );
        drop(state);
        self.wake();
        id
    }

    pub fn disconnect(&self, id: u64) {
        let mut state = self.state.lock().unwrap();
        state.connections.remove(&id);
        prune_content_versions(&mut state);
        drop(state);
        self.changed
            .send_modify(|version| *version = version.wrapping_add(1));
    }

    #[must_use]
    pub fn snapshot(&self) -> Vec<ClientBinding> {
        self.state
            .lock()
            .unwrap()
            .connections
            .iter()
            .map(|(&id, connection)| ClientBinding::for_connection(id, connection))
            .collect()
    }

    pub(crate) fn has_session(&self, session: &str) -> bool {
        self.state
            .lock()
            .unwrap()
            .connections
            .values()
            .any(|connection| connection.sessions.contains(session))
    }

    /// Keep the old attachment during a native switch only while its transport
    /// remains connected. Closing the transport always ends this candidate.
    #[must_use]
    pub fn awaiting_replacement(&self, session: &str) -> bool {
        self.state.lock().unwrap().connections.values().any(|c| {
            c.previous
                .as_ref()
                .is_some_and(|(id, when)| id == session && when.elapsed() < Duration::from_mins(2))
        })
    }

    #[must_use]
    pub fn lifecycle_since(&self, sequence: u64) -> Vec<(u64, AgentEvent)> {
        self.state
            .lock()
            .unwrap()
            .lifecycle
            .iter()
            .filter(|(id, _)| *id > sequence)
            .cloned()
            .collect()
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub fn client_message(&self, connection: u64, message: &Value) {
        let mut state = self.state.lock().unwrap();
        let Some(c) = state.connections.get_mut(&connection) else {
            return;
        };
        let Some(method) = message["method"].as_str() else {
            return;
        };
        if method == "initialize" {
            c.client_name = message["params"]["clientInfo"]["name"]
                .as_str()
                .map(str::to_owned);
            drop(state);
            self.wake();
            return;
        }
        if matches!(
            method,
            "thread/start" | "thread/resume" | "thread/fork" | "thread/unsubscribe"
        ) && let Some(id) = message
            .get("id")
            .filter(|id| id.is_string() || id.is_number())
        {
            if method == "thread/start" && message["params"]["ephemeral"] == true {
                return;
            }
            c.pending.insert(
                id.to_string(),
                PendingRequest {
                    method: method.to_owned(),
                    thread: message["params"]["threadId"].as_str().map(str::to_owned),
                    switch: (method == "thread/start")
                        .then(|| c.requested_switch.clone())
                        .flatten(),
                },
            );
        }
    }

    pub fn server_message(&self, connection: u64, message: &Value) {
        // A server request can reuse a client request's id. It is not its response.
        if let Some(method) = message.get("method") {
            if method == TITLE_NOTIFICATION {
                self.observe_title_update(connection, message);
            }
            return;
        }
        let mut state = self.state.lock().unwrap();
        let Some(c) = state.connections.get_mut(&connection) else {
            return;
        };
        let Some(id) = message.get("id") else { return };
        let Some(PendingRequest {
            method,
            thread,
            switch,
        }) = c.pending.remove(&id.to_string())
        else {
            return;
        };
        let Some(result) = message.get("result") else {
            return;
        };
        let mut events = Vec::new();
        if method == "thread/unsubscribe" {
            if matches!(
                result["status"].as_str(),
                Some("unsubscribed" | "notSubscribed" | "notLoaded")
            ) && let Some(thread) = thread
                && c.sessions.remove(&thread)
            {
                c.previous = Some((thread.clone(), Instant::now()));
                if let Some((fresh, when)) = c.fresh.take()
                    && fresh != thread
                    && when.elapsed() < Duration::from_mins(2)
                {
                    c.previous = None;
                    events.extend(replacement_events(&c.client_id, thread, fresh));
                }
            }
        } else if let Some(thread) = result["thread"]["id"].as_str() {
            if result["thread"]["ephemeral"] == true {
                return;
            }
            c.sessions.insert(thread.to_owned());
            if method == "thread/start" && result["thread"]["source"].get("subAgent").is_none() {
                let requested = switch.filter(|intent| {
                    c.requested_switch.as_ref() == Some(intent)
                        && intent.1.elapsed() < Duration::from_secs(30)
                });
                if let Some((previous, _, _)) = requested.filter(|(old, ..)| old != thread) {
                    c.requested_switch = None;
                    c.previous = None;
                    c.fresh = None;
                    c.sessions.remove(&previous);
                    events.extend(replacement_events(&c.client_id, previous, thread.into()));
                } else if let Some((previous, when)) = c.previous.take()
                    && when.elapsed() < Duration::from_mins(2)
                    && previous != thread
                {
                    c.requested_switch = None;
                    events.extend(replacement_events(&c.client_id, previous, thread.into()));
                } else {
                    c.fresh = Some((thread.into(), Instant::now()));
                }
            } else if method == "thread/resume" {
                c.previous = None;
                c.fresh = None;
            }
        }
        prune_content_versions(&mut state);
        for event in events {
            state.publish(event);
        }
        drop(state);
        self.changed
            .send_modify(|version| *version = version.wrapping_add(1));
    }
}

fn replacement_events(client_id: &str, previous: String, replacement: String) -> [AgentEvent; 2] {
    [
        AgentEvent::SessionSwitchStarted {
            session_id: previous.clone(),
            client_id: client_id.into(),
        },
        AgentEvent::SessionReplaced {
            session_id: previous,
            replacement_session_id: replacement,
            client_id: client_id.into(),
        },
    ]
}

fn prune_content_versions(state: &mut State) {
    let owned = state
        .connections
        .values()
        .flat_map(|c| c.sessions.iter())
        .collect::<BTreeSet<_>>();
    state
        .content_versions
        .retain(|session, _| owned.contains(session));
}

fn process_identity(pid: Option<u32>) -> Option<String> {
    let pid = pid?;
    let output = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "lstart="])
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let started = String::from_utf8(output.stdout).ok()?;
    let started = started.trim();
    (!started.is_empty()).then(|| format!("process:{pid}:{started}"))
}

#[cfg(test)]
mod switch_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pane_binding_rejects_shared_threads_and_reused_pids() {
        use agentix_domain::{MultiplexerKind, TerminalLocation};

        let registry = ClientRegistry::default();
        let pid = std::process::id();
        let client = registry.connect(Some(pid));
        let bind = |connection| {
            registry.client_message(connection, &json!({"id":1,"method":"thread/start"}));
            registry.server_message(connection, &json!({"id":1,"result":{"thread":{"id":"a"}}}));
        };
        bind(client);
        let terminal = TerminalLocation {
            multiplexer: MultiplexerKind::Tmux,
            session: "work".into(),
            window_index: "1".into(),
            window_name: "shell".into(),
            pane_index: "0".into(),
            pane_id: "%1".into(),
        };
        let panes = HashMap::from([(pid, terminal.clone())]);
        assert_eq!(registry.session_terminals(&panes).get("a"), Some(&terminal));

        let other = registry.connect(None);
        bind(other);
        assert!(registry.session_terminals(&panes).is_empty());
        registry.disconnect(other);
        assert_eq!(registry.session_terminals(&panes).get("a"), Some(&terminal));

        registry
            .state
            .lock()
            .unwrap()
            .connections
            .get_mut(&client)
            .unwrap()
            .client_id = format!("process:{pid}:prior-process");
        assert!(registry.session_terminals(&panes).is_empty());
    }

    #[test]
    fn expired_or_rearmed_intents_cannot_match_an_old_start_response() {
        for expired in [true, false] {
            let r = ClientRegistry::default();
            let c = r.connect(None);
            r.client_message(c, &json!({"id":1,"method":"thread/resume","params":{}}));
            r.server_message(c, &json!({"id":1,"result":{"thread":{"id":"old"}}}));
            let owner = r.snapshot()[0].client_id.clone();
            assert!(r.set_requested_switch("old", &owner, true));
            if expired {
                r.state
                    .lock()
                    .unwrap()
                    .connections
                    .get_mut(&c)
                    .unwrap()
                    .requested_switch
                    .as_mut()
                    .unwrap()
                    .1 -= Duration::from_secs(31);
            }
            r.client_message(c, &json!({"id":2,"method":"thread/start","params":{}}));
            if !expired {
                assert!(r.set_requested_switch("old", &owner, false));
                assert!(r.set_requested_switch("old", &owner, true));
            }
            r.server_message(c, &json!({"id":2,"result":{"thread":{"id":"stale"}}}));
            assert!(r.lifecycle_since(0).is_empty());
            assert!(r.snapshot()[0].sessions.contains(&"old".into()));
        }
    }
}
