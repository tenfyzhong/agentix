//! Session discovery, metadata and durable binding transitions.
use super::{EngineError, presentation::session_name, topic_titles::TopicTitles};
use crate::{
    AgentAdapter, AgentError, AttachOutcome, BindingTable, ChannelAdapter, ChannelKind,
    ConversationRef, DeliveryClass, EventImportance, HistoryPage, SessionId, SessionSummary,
    SqliteState,
};
use agentix_storage::StoredSessionTopic;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::Future,
    sync::{Arc, Mutex as StdMutex},
    task::Poll,
};
use tokio::sync::Mutex;

#[derive(Debug, Clone, Default)]
pub(super) struct HistoryCursors {
    pub(super) older: Option<String>,
    pub(super) newer: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RestoredBindingStatus {
    Attached,
    Offline,
    Detached,
}

pub(super) struct SessionService {
    state: SqliteState,
    pub(super) cleanup: super::subscription_cleanup::SubscriptionCleanup,
    pub(super) topic_titles: Arc<TopicTitles>,
    transitions: Mutex<()>,
    pub(super) bindings: Mutex<BindingTable>,
    pub(super) cache: Arc<Mutex<HashMap<SessionId, SessionSummary>>>,
    title_read: Mutex<Option<TitleRead>>,
    title_observations: Arc<StdMutex<TitleObservations>>,
    title_retry_after: Mutex<HashMap<SessionId, tokio::time::Instant>>,
    title_queue: Arc<Mutex<TitleQueue>>,
    pub(super) history_cursors: Mutex<HashMap<ConversationRef, HistoryCursors>>,
}

#[derive(Default)]
struct TitleObservations {
    revision: u64,
    names: HashMap<SessionId, (u64, String)>,
}

impl TitleObservations {
    fn record(&mut self, session: &SessionId, name: &str) {
        self.revision += 1;
        self.names
            .insert(session.clone(), (self.revision, name.to_owned()));
    }

    fn merge(&mut self, summary: &mut SessionSummary, read_revision: u64) {
        if let Some((revision, name)) = self.names.get(&summary.id)
            && (*revision > read_revision || session_name(summary).is_none())
        {
            summary.name = Some(name.clone());
        } else if let Some(name) = session_name(summary) {
            self.record(&summary.id, name);
        }
    }
}

struct TitleRead(tokio::task::JoinHandle<()>);

impl Drop for TitleRead {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum TitleRequest {
    Foreground(SessionId),
    Restored(HashSet<SessionId>),
}

#[derive(Default)]
struct TitleQueue {
    foreground: VecDeque<SessionId>,
    restored: Vec<SessionId>,
    pending: HashSet<SessionId>,
    running: bool,
}

impl TitleQueue {
    fn enqueue_and_start(&mut self, request: TitleRequest) -> bool {
        match request {
            TitleRequest::Foreground(session) => {
                if self.pending.len() >= 1024 || !self.pending.insert(session.clone()) {
                    return false;
                }
                self.foreground.push_back(session);
            }
            TitleRequest::Restored(sessions) => self.restored.extend(sessions),
        }
        !std::mem::replace(&mut self.running, true)
    }

    fn next(&mut self) -> Option<(SessionId, bool)> {
        if let Some(session) = self.foreground.pop_front() {
            return Some((session, false));
        }
        // The durable startup snapshot has its own backlog so a busy reader
        // neither drops saved topics nor exhausts capacity for live requests.
        if let Some(session) = self.restored.pop() {
            self.pending.insert(session.clone());
            return Some((session, true));
        }
        self.running = false;
        None
    }
}

impl SessionService {
    pub(super) fn new(state: SqliteState, agent: Arc<dyn AgentAdapter>) -> Self {
        Self {
            state,
            cleanup: super::subscription_cleanup::SubscriptionCleanup::default(),
            topic_titles: Arc::new(TopicTitles::new(agent)),
            transitions: Mutex::new(()),
            bindings: Mutex::new(BindingTable::default()),
            cache: Arc::new(Mutex::new(HashMap::new())),
            title_read: Mutex::new(None),
            title_observations: Arc::default(),
            title_retry_after: Mutex::new(HashMap::new()),
            title_queue: Arc::default(),
            history_cursors: Mutex::new(HashMap::new()),
        }
    }
    pub(super) fn with_topic_channels(
        self,
        channels: HashMap<ChannelKind, Arc<dyn ChannelAdapter>>,
    ) -> Self {
        self.topic_titles.replace_channels(channels);
        self
    }
}

impl SessionService {
    pub(super) async fn record_flat_chat(
        &self,
        parent: &ConversationRef,
    ) -> Result<(), EngineError> {
        Ok(self.state.record_flat_chat(parent).await?)
    }

    pub(super) async fn topic_title(&self, session: &SessionId) -> String {
        self.cache
            .lock()
            .await
            .get(session)
            .and_then(super::presentation::session_title)
            .unwrap_or_else(|| super::short_identifier(session.native_str()))
            .to_owned()
    }

    pub(super) async fn ensure_topic(
        &self,
        channel: &dyn crate::ChannelAdapter,
        conversation: &ConversationRef,
        session: &SessionId,
        label: &str,
    ) -> Result<ConversationRef, EngineError> {
        let parent = conversation
            .topic_parts()
            .map_or_else(|| conversation.clone(), |(parent, _)| parent);
        let _guard = self.topic_titles.lock(session).await;
        let root = if let Some(root) = self.state.session_topic(&parent, session).await? {
            root
        } else {
            let proposed = uuid::Uuid::new_v4().to_string();
            let receipt = self
                .state
                .claim_topic_root(&parent, session, &proposed)
                .await?;
            let name = self.named_title(session).await;
            let view = crate::OutboundView::text(
                name.as_deref().map_or_else(
                    || label.to_owned(),
                    |name| self.topic_titles.root_title(session, name),
                ),
                format!(
                    "Session {}\n\nTopic reference: {receipt}",
                    super::short_identifier(session.native_str())
                ),
            );
            let root = if receipt == proposed {
                match channel.send(&parent, &view).await {
                    Ok(message) => message.message_id,
                    Err(error) => {
                        if !matches!(error, crate::ChannelError::Transport(_)) {
                            self.state
                                .release_topic_root(&parent, session, &receipt)
                                .await?;
                        }
                        return Err(error.into());
                    }
                }
            } else {
                channel.recover_topic_root(&parent, &receipt).await?.ok_or_else(|| {
                    EngineError::InvalidInput(format!("Delivery of topic {receipt} is unconfirmed. Check the original chat before retrying."))
                })?
            };
            let saved = self
                .state
                .save_session_topic(&parent, session, &root)
                .await?;
            if receipt == proposed && saved == root {
                let topic = StoredSessionTopic {
                    parent: parent.clone(),
                    root,
                    exited: false,
                    rendered_title: None,
                    rendered_body: None,
                };
                self.state
                    .mark_topic_rendered(&topic, session, &view.title, &view.body)
                    .await?;
            } else if let Some(name) = name {
                self.topic_titles.schedule(&self.state, session, &name);
            }
            self.state
                .release_topic_root(&parent, session, &receipt)
                .await?;
            saved
        };
        let topic = parent.with_topic_root(&root);
        channel.register_session_topic(&topic).await;
        Ok(topic)
    }

    /// Give a first background card a bounded chance to use uncached metadata.
    /// Timing out preserves the shared reader for subsequent notifications.
    pub(super) async fn await_background_title(&self, session_id: &SessionId) {
        let _ = tokio::time::timeout(std::time::Duration::from_millis(50), async {
            if self.has_title(session_id).await {
                return;
            }
            let mut reader = self.title_read.lock().await;
            if let Some(read) = reader.as_mut() {
                let _ = (&mut read.0).await;
                reader.take();
            }
        })
        .await;
    }

    pub(super) async fn current(&self, conversation: &ConversationRef) -> Option<SessionId> {
        self.bindings
            .lock()
            .await
            .current_session(conversation)
            .cloned()
    }

    pub(super) async fn session_for_command_context(
        &self,
        conversation: &ConversationRef,
        topic_mode: bool,
    ) -> Result<Option<SessionId>, EngineError> {
        let current = self.current(conversation).await;
        if current.is_none()
            && topic_mode
            && let Some((parent, root)) = conversation.topic_parts()
        {
            return Ok(self.state.topic_session(&parent, root).await?);
        }
        Ok(current)
    }

    pub(super) async fn bound_conversation(&self, session: &SessionId) -> Option<ConversationRef> {
        self.bindings
            .lock()
            .await
            .bound_conversation(session)
            .cloned()
    }

    pub(super) async fn attach_at_epoch(
        &self,
        conversation: ConversationRef,
        session: SessionId,
        previous_session_active: bool,
        epoch: u64,
    ) -> AttachOutcome {
        self.bindings.lock().await.attach_at_epoch(
            conversation,
            session,
            previous_session_active,
            epoch,
        )
    }

    pub(super) async fn detach(
        &self,
        conversation: &ConversationRef,
        keep_draining: bool,
    ) -> Option<SessionId> {
        self.bindings
            .lock()
            .await
            .detach(conversation, keep_draining)
    }

    pub(super) async fn epoch(&self, conversation: &ConversationRef) -> u64 {
        self.bindings.lock().await.epoch(conversation)
    }

    pub(super) async fn route(
        &self,
        session: &SessionId,
        importance: EventImportance,
    ) -> Option<(ConversationRef, DeliveryClass)> {
        self.bindings.lock().await.route(session, importance)
    }

    pub(super) async fn finish_draining(&self, session: &SessionId) {
        self.bindings.lock().await.finish_draining(session);
    }
}

pub(super) struct BindingTransition {
    pub(super) outcome: AttachOutcome,
    pub(super) persisted_previous: Option<SessionId>,
}

impl SessionService {
    /// Serializes only local state changes; subscription and IM I/O run outside this gate.
    pub(super) async fn commit_binding(
        &self,
        conversation: &ConversationRef,
        session: &SessionId,
        previous_active: bool,
    ) -> Result<BindingTransition, EngineError> {
        let _guard = self.transitions.lock().await;
        let persistent = self.state.attach(conversation, session).await?;
        let outcome = self
            .attach_at_epoch(
                conversation.clone(),
                session.clone(),
                previous_active,
                persistent.epoch,
            )
            .await;
        debug_assert_eq!(persistent.epoch, outcome.epoch);
        Ok(BindingTransition {
            outcome,
            persisted_previous: persistent.previous_session,
        })
    }

    pub(super) async fn commit_detach(
        &self,
        conversation: &ConversationRef,
        active: bool,
    ) -> Result<SessionId, EngineError> {
        let _guard = self.transitions.lock().await;
        self.state.detach(conversation).await?;
        self.detach(conversation, active)
            .await
            .ok_or(EngineError::NoCurrentSession)
    }

    pub(super) async fn restore_binding(
        &self,
        agent: &dyn AgentAdapter,
        conversation: &ConversationRef,
        session: &SessionId,
    ) -> Result<RestoredBindingStatus, EngineError> {
        if let Some(switch) = self.state.session_switch(conversation).await?
            && switch.target.is_none()
            && switch.paused.is_none()
        {
            self.attach_at_epoch(conversation.clone(), session.clone(), false, switch.epoch)
                .await;
            return Ok(RestoredBindingStatus::Offline);
        }
        if let Some(pending) = self.cleanup.pending(session) {
            super::subscription_cleanup::wait(pending).await;
        }
        let status = match agent.attach(session).await {
            Ok(()) => RestoredBindingStatus::Attached,
            Err(AgentError::Unavailable(reason)) => {
                tracing::warn!(%reason, ?conversation, %session, "saved agent session is offline; retaining binding until reconnect");
                RestoredBindingStatus::Offline
            }
            Err(AgentError::Rejected(reason)) => {
                tracing::warn!(%reason, ?conversation, %session, "saved agent session is no longer attachable");
                self.state.detach(conversation).await?;
                return Ok(RestoredBindingStatus::Detached);
            }
            Err(error) => return Err(error.into()),
        };
        let epoch = self.state.binding_epoch(conversation).await?;
        self.attach_at_epoch(conversation.clone(), session.clone(), false, epoch)
            .await;
        Ok(status)
    }

    pub(super) async fn filtered_sessions(
        &self,
        agent: &dyn AgentAdapter,
        kind: Option<crate::AgentKind>,
    ) -> Result<Vec<SessionSummary>, EngineError> {
        let mut result = Vec::new();
        let mut cursor = None;
        let mut seen = HashSet::new();
        loop {
            let page = agent.list_sessions(cursor, 25).await?;
            result.extend(page.sessions.into_iter().filter(|session| {
                kind.is_none_or(|kind| {
                    crate::SessionKey::decode(&session.id).is_some_and(|key| key.agent == kind)
                })
            }));
            if result.len() >= 25 {
                result.truncate(25);
                break;
            }
            let Some(next) = page.next_cursor else {
                break;
            };
            if !seen.insert(next.clone()) {
                break;
            }
            cursor = Some(next);
        }
        Ok(result)
    }

    pub(super) async fn remember_history_cursors(
        &self,
        conversation: &ConversationRef,
        history: &HistoryPage,
    ) {
        self.history_cursors.lock().await.insert(
            conversation.clone(),
            HistoryCursors {
                older: history.older_cursor.clone(),
                newer: history.newer_cursor.clone(),
            },
        );
    }

    pub(super) async fn named_title(&self, session: &SessionId) -> Option<String> {
        self.cache
            .lock()
            .await
            .get(session)
            .and_then(session_name)
            .map(str::to_owned)
    }

    pub(super) fn title_revision(&self) -> u64 {
        self.title_observations.lock().unwrap().revision
    }

    pub(super) async fn set_session_title(&self, session: &SessionId, title: String) {
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        let mut cache = self.cache.lock().await;
        let summary = cache
            .entry(session.clone())
            .or_insert_with(|| SessionSummary {
                id: session.clone(),
                name: None,
                preview: None,
                cwd: None,
                updated_at: None,
                status: crate::SessionStatus::Unknown,
                terminal: None,
            });
        summary.name = Some(title.to_owned());
        self.title_observations
            .lock()
            .unwrap()
            .record(session, title);
        self.topic_titles.schedule(&self.state, session, title);
    }

    pub(super) async fn remember_session_summary(
        &self,
        summary: &mut SessionSummary,
        read_revision: u64,
    ) {
        let mut cache = self.cache.lock().await;
        self.title_observations
            .lock()
            .unwrap()
            .merge(summary, read_revision);
        if session_name(summary).is_none() {
            summary.name = cache
                .get(&summary.id)
                .and_then(|cached| cached.name.clone());
        }
        cache.insert(summary.id.clone(), summary.clone());
    }

    /// Queue remote work after delivering the picker. A rename may have arrived during delivery.
    pub(super) async fn schedule_listed_topic_titles(
        &self,
        listed: &[SessionSummary],
        topic_chat: Option<&ConversationRef>,
    ) {
        let parent = topic_chat.and_then(|chat| chat.topic_parts().map(|(parent, _)| parent));
        let verify_parent = parent.as_ref().or(topic_chat);
        let cache = self.cache.lock().await;
        for session in listed {
            if let Some(name) = cache.get(&session.id).and_then(session_name) {
                self.topic_titles
                    .schedule_update(&self.state, &session.id, name, verify_parent);
            }
        }
    }

    async fn has_title(&self, session_id: &SessionId) -> bool {
        self.cache
            .lock()
            .await
            .get(session_id)
            .is_some_and(|summary| super::presentation::session_title(summary).is_some())
    }

    /// Bound retries triggered by streaming output; explicit attachment and
    /// resumption may still request metadata immediately after clearing the cache.
    pub(super) async fn refresh_session_title(
        &self,
        agent: Arc<dyn AgentAdapter>,
        session_id: &SessionId,
    ) {
        if self.named_title(session_id).await.is_some() {
            return;
        }
        let now = tokio::time::Instant::now();
        let mut retry_after = self.title_retry_after.lock().await;
        if retry_after
            .get(session_id)
            .is_some_and(|deadline| *deadline > now)
        {
            return;
        }
        retry_after.retain(|_, deadline| *deadline > now);
        if retry_after.len() >= 1024 {
            return;
        }
        retry_after.insert(session_id.clone(), now + std::time::Duration::from_secs(5));
        drop(retry_after);
        self.cache_session_summary(agent, session_id).await;
    }

    /// Poll cached metadata once, then let one owned reader finish off the
    /// foreground path. All callers share one metadata reader and cache.
    pub(super) async fn cache_session_summary(
        &self,
        agent: Arc<dyn AgentAdapter>,
        session_id: &SessionId,
    ) {
        if self.named_title(session_id).await.is_some() {
            return;
        }
        self.schedule_title_reads(agent, TitleRequest::Foreground(session_id.clone()))
            .await;
    }

    pub(super) async fn cache_restored_topic_summaries(
        &self,
        agent: Arc<dyn AgentAdapter>,
        sessions: HashSet<SessionId>,
    ) {
        if !sessions.is_empty() {
            self.schedule_title_reads(agent, TitleRequest::Restored(sessions))
                .await;
        }
    }

    async fn schedule_title_reads(&self, agent: Arc<dyn AgentAdapter>, request: TitleRequest) {
        let mut reader = self.title_read.lock().await;
        if let TitleRequest::Foreground(session) = &request
            && self.named_title(session).await.is_some()
        {
            return;
        }
        let background_only = matches!(request, TitleRequest::Restored(_));
        if !self.title_queue.lock().await.enqueue_and_start(request) {
            return;
        }
        let cache = self.cache.clone();
        let queue = self.title_queue.clone();
        let topic_titles = Arc::downgrade(&self.topic_titles);
        let observations = self.title_observations.clone();
        let state = self.state.clone();
        let mut fetch = Box::pin(async move {
            loop {
                let work = queue.lock().await.next();
                let Some((session, restored)) = work else {
                    break;
                };
                let already_named = {
                    let sessions = cache.lock().await;
                    let name = sessions.get(&session).and_then(session_name);
                    if restored
                        && let Some(name) = name
                        && let Some(topic_titles) = topic_titles.upgrade()
                    {
                        topic_titles.schedule(&state, &session, name);
                    }
                    name.is_some()
                };
                if already_named {
                    queue.lock().await.pending.remove(&session);
                    continue;
                }
                let read_revision = observations.lock().unwrap().revision;
                match tokio::time::timeout(
                    std::time::Duration::from_secs(1),
                    agent.session_metadata(&session),
                )
                .await
                {
                    Ok(Ok(summaries)) => {
                        let mut sessions = cache.lock().await;
                        for mut summary in summaries {
                            observations
                                .lock()
                                .unwrap()
                                .merge(&mut summary, read_revision);
                            let cached = sessions
                                .entry(summary.id.clone())
                                .and_modify(|cached| {
                                    if session_name(cached).is_none() {
                                        cached.name.clone_from(&summary.name);
                                    }
                                    if cached.preview.is_none() {
                                        cached.preview.clone_from(&summary.preview);
                                    }
                                })
                                .or_insert(summary);
                            if let Some(name) = session_name(cached)
                                && let Some(topic_titles) = topic_titles.upgrade()
                            {
                                topic_titles.schedule(&state, &cached.id, name);
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        tracing::debug!(%error, %session, "failed to load session title");
                    }
                    Err(_) => {
                        tracing::debug!(%session, "session title lookup exceeded its deadline");
                    }
                }
                queue.lock().await.pending.remove(&session);
            }
        });
        if background_only
            || !std::future::poll_fn(|cx| Poll::Ready(fetch.as_mut().poll(cx).is_ready())).await
        {
            *reader = Some(TitleRead(tokio::spawn(fetch)));
        }
    }
}
