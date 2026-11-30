//! Reconcile a topic root in place once authoritative session metadata arrives.

use crate::{
    AgentAdapter, ChannelAdapter, ChannelError, ChannelKind, ConversationRef, MessageRef,
    OutboundView, SessionId, SqliteState,
};
use agentix_domain::DeliveryAttempt;
use agentix_storage::StoredSessionTopic;
use futures_util::{StreamExt, stream};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::task::JoinSet;

use super::EngineError;

const CONCURRENT_TOPIC_UPDATES: usize = 8;
const RETRY_DELAYS: [Duration; 2] = [Duration::from_millis(250), Duration::from_secs(1)];

pub(super) struct TopicTitles {
    agent: Mutex<Arc<dyn AgentAdapter>>,
    roots: TopicRoots,
    work: Arc<Mutex<Work>>,
}

type TopicChannels = HashMap<ChannelKind, Arc<dyn ChannelAdapter>>;
type RootLocks = HashMap<SessionId, Weak<tokio::sync::Mutex<()>>>;

#[derive(Clone, Default)]
struct TopicRoots {
    channels: Arc<Mutex<TopicChannels>>,
    locks: Arc<Mutex<RootLocks>>,
}

#[derive(Default)]
struct Work {
    pending: HashMap<SessionId, TitleUpdate>,
    waiting: VecDeque<SessionId>,
    running: bool,
    workers: JoinSet<()>,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct TitleUpdate {
    title: String,
    all_topics: bool,
    verify_parents: HashSet<ConversationRef>,
    // A picker queued during a remote read needs a fresh observation after that read.
    verification_revision: u64,
}

impl TopicTitles {
    pub(super) fn new(agent: Arc<dyn AgentAdapter>) -> Self {
        Self {
            agent: Mutex::new(agent),
            roots: TopicRoots::default(),
            work: Arc::default(),
        }
    }

    pub(super) fn replace_channels(&self, mut channels: TopicChannels) {
        channels.remove(&ChannelKind::Telegram);
        *self.roots.channels.lock().unwrap() = channels;
    }

    pub(super) fn replace_agent(&self, agent: Arc<dyn AgentAdapter>) {
        *self.agent.lock().unwrap() = agent;
    }

    pub(super) async fn lock(&self, session: &SessionId) -> tokio::sync::OwnedMutexGuard<()> {
        self.roots.lock(session).await
    }

    pub(super) fn root_title(&self, session: &SessionId, name: &str) -> String {
        let agent_name = self.agent.lock().unwrap().session_display_name(session);
        super::presentation::qualified_session_title(agent_name, session, Some(name))
    }

    pub(super) fn schedule(&self, state: &SqliteState, session: &SessionId, name: &str) {
        self.schedule_update(state, session, name, None);
    }

    pub(super) fn schedule_update(
        &self,
        state: &SqliteState,
        session: &SessionId,
        name: &str,
        verify_parent: Option<&ConversationRef>,
    ) {
        if self.roots.channels.lock().unwrap().is_empty() {
            return;
        }
        let title = self.root_title(session, name);
        let mut work = self.work.lock().unwrap();
        while let Some(result) = work.workers.try_join_next() {
            if let Err(error) = result {
                tracing::warn!(%error, "session topic title worker stopped unexpectedly");
                work.waiting = work.pending.keys().cloned().collect();
                work.running = false;
            }
        }
        if !work.pending.contains_key(session) {
            work.waiting.push_back(session.clone());
        }
        let update = work.pending.entry(session.clone()).or_default();
        update.title = title;
        if let Some(parent) = verify_parent {
            update.verify_parents.insert(parent.clone());
            update.verification_revision += 1;
        } else {
            update.all_topics = true;
        }
        if !work.running {
            work.running = true;
            work.workers.spawn(run(
                Arc::downgrade(&self.work),
                self.roots.clone(),
                state.clone(),
            ));
        }
    }

    pub(super) async fn patch_lifecycle(
        &self,
        state: &SqliteState,
        session: &SessionId,
        changed: &[(ConversationRef, String)],
        known_name: Option<&str>,
    ) -> Result<(), EngineError> {
        for topic in state.session_topics_for_session(session).await? {
            if !changed
                .iter()
                .any(|(parent, root)| *parent == topic.parent && *root == topic.root)
            {
                continue;
            }
            let Some(channel) = self.roots.channel(&topic.parent) else {
                continue;
            };
            let update = async {
                let Some(mut view) = current_view(channel.as_ref(), &topic).await? else {
                    return Ok(());
                };
                if let Some(name) = known_name {
                    view.title = self.root_title(session, name);
                }
                view.body = lifecycle_label(topic.exited).into();
                patch_root(channel.as_ref(), state, session, &topic, &view).await
            };
            if let Err(error) = update.await {
                tracing::warn!(%error, %session, root = %topic.root, "could not update session topic root");
            }
        }
        Ok(())
    }
}

impl TopicRoots {
    async fn lock(&self, session: &SessionId) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.locks.lock().unwrap();
            locks.retain(|_, lock| lock.strong_count() > 0);
            let entry = locks.entry(session.clone()).or_default();
            entry.upgrade().unwrap_or_else(|| {
                let lock = Arc::new(tokio::sync::Mutex::new(()));
                *entry = Arc::downgrade(&lock);
                lock
            })
        };
        lock.lock_owned().await
    }

    fn channel(&self, parent: &ConversationRef) -> Option<Arc<dyn ChannelAdapter>> {
        self.channels
            .lock()
            .unwrap()
            .get(&parent.channel)
            .filter(|channel| channel.supports_session_topics(parent))
            .cloned()
    }

    async fn update_titles(
        &self,
        state: &SqliteState,
        session: &SessionId,
        request: &TitleUpdate,
    ) -> Result<(), EngineError> {
        let mut result = Ok(());
        for topic in state.session_topics_for_session(session).await? {
            let verify = request.verify_parents.contains(&topic.parent);
            if !verify && !request.all_topics {
                continue;
            }
            let Some(channel) = self.channel(&topic.parent) else {
                continue;
            };
            let update = async {
                let current = if verify {
                    channel
                        .existing_topic_root(&topic.parent, &topic.root)
                        .await?
                } else {
                    current_view(channel.as_ref(), &topic).await?
                };
                let Some(mut view) = current else {
                    return Ok(());
                };
                // A picker checks only the header. Keep the observed remote body on a title repair.
                let body = if !verify && (topic.exited || view.body == lifecycle_label(true)) {
                    lifecycle_label(topic.exited)
                } else {
                    &view.body
                };
                let title = request.title.as_str();
                // The database keeps the full title even on channels with shorter visible headers.
                let title_matches =
                    view.title == title || channel.topic_root_title_matches(&view.title, title);
                if title_matches && view.body == body {
                    if topic.rendered_title.as_deref() != Some(title)
                        || topic.rendered_body.as_deref() != Some(body)
                    {
                        state
                            .mark_topic_rendered(&topic, session, title, body)
                            .await?;
                    }
                    return Ok(());
                }
                view.body = body.to_owned();
                view.title = title.to_owned();
                patch_root(channel.as_ref(), state, session, &topic, &view).await
            };
            if let Err(error) = update.await {
                result = Err(error);
            }
        }
        result
    }
}

pub(super) fn lifecycle_label(exited: bool) -> &'static str {
    if exited {
        "Session exited"
    } else {
        "Session resumed"
    }
}

async fn current_view(
    channel: &dyn ChannelAdapter,
    topic: &StoredSessionTopic,
) -> Result<Option<OutboundView>, ChannelError> {
    match (&topic.rendered_title, &topic.rendered_body) {
        (Some(title), Some(body)) => Ok(Some(OutboundView::text(title, body))),
        _ => {
            channel
                .existing_topic_root(&topic.parent, &topic.root)
                .await
        }
    }
}

async fn patch_root(
    channel: &dyn ChannelAdapter,
    state: &SqliteState,
    session: &SessionId,
    topic: &StoredSessionTopic,
    view: &OutboundView,
) -> Result<(), EngineError> {
    let message = MessageRef::new(topic.parent.clone(), &topic.root);
    // A lost reply can mean the edit actually succeeded. Retry the root ID itself.
    DeliveryAttempt::default()
        .run(channel.update(&topic.parent, &message, view))
        .await?;
    state
        .mark_topic_rendered(topic, session, &view.title, &view.body)
        .await?;
    Ok(())
}

async fn run(work: Weak<Mutex<Work>>, roots: TopicRoots, state: SqliteState) {
    loop {
        let batch = {
            let Some(shared) = work.upgrade() else {
                return;
            };
            let mut shared = shared.lock().unwrap();
            if shared.waiting.is_empty() {
                shared.running = false;
                return;
            }
            let count = shared.waiting.len().min(CONCURRENT_TOPIC_UPDATES);
            shared.waiting.drain(..count).collect::<Vec<_>>()
        };
        stream::iter(batch)
            .for_each_concurrent(CONCURRENT_TOPIC_UPDATES, |session| {
                update_session(&work, &roots, &state, session)
            })
            .await;
    }
}

async fn update_session(
    work: &Weak<Mutex<Work>>,
    roots: &TopicRoots,
    state: &SqliteState,
    session: SessionId,
) {
    let mut retries = 0;
    loop {
        let guard = roots.lock(&session).await;
        let Some(request) = work
            .upgrade()
            .and_then(|work| work.lock().unwrap().pending.get(&session).cloned())
        else {
            return;
        };
        let result = roots.update_titles(state, &session, &request).await;
        drop(guard);
        let Some(shared) = work.upgrade() else {
            return;
        };
        let delay = {
            let mut work = shared.lock().unwrap();
            if work.pending.get(&session) != Some(&request) {
                retries = 0;
                continue;
            }
            match result {
                Err(error) if retries < RETRY_DELAYS.len() => {
                    tracing::debug!(%error, %session, "retrying session topic title update");
                    let delay = RETRY_DELAYS[retries];
                    retries += 1;
                    delay
                }
                result => {
                    work.pending.remove(&session);
                    if let Err(error) = result {
                        tracing::warn!(%error, %session, "failed to update session topic title");
                    }
                    return;
                }
            }
        };
        drop(shared);
        tokio::time::sleep(delay).await;
    }
}
