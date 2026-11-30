//! Reconcile a topic root in place once authoritative session metadata arrives.

use crate::{
    AgentAdapter, ChannelAdapter, ChannelError, ChannelKind, ConversationRef, MessageRef,
    OutboundView, SessionId, SqliteState,
};
use agentix_domain::DeliveryAttempt;
use agentix_storage::StoredSessionTopic;
use futures_util::{StreamExt, stream};
use std::collections::{HashMap, VecDeque};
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
    pending: HashMap<SessionId, String>,
    waiting: VecDeque<SessionId>,
    running: bool,
    workers: JoinSet<()>,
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
        if let Some(pending) = work.pending.get_mut(session) {
            *pending = title;
        } else {
            work.pending.insert(session.clone(), title);
            work.waiting.push_back(session.clone());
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
        title: &str,
    ) -> Result<(), EngineError> {
        let mut result = Ok(());
        for topic in state.session_topics_for_session(session).await? {
            let Some(channel) = self.channel(&topic.parent) else {
                continue;
            };
            let update = async {
                let Some(mut view) = current_view(channel.as_ref(), &topic).await? else {
                    return Ok(());
                };
                let body = if topic.exited || view.body == lifecycle_label(true) {
                    lifecycle_label(topic.exited)
                } else {
                    &view.body
                };
                if view.title == title && view.body == body {
                    if topic.rendered_title.is_none() {
                        state
                            .mark_topic_rendered(&topic, session, &view.title, &view.body)
                            .await?;
                    }
                    return Ok(());
                }
                // Preserve root content and any newer durable lifecycle state.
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
        let Some(title) = work
            .upgrade()
            .and_then(|work| work.lock().unwrap().pending.get(&session).cloned())
        else {
            return;
        };
        let result = roots.update_titles(state, &session, &title).await;
        drop(guard);
        let Some(shared) = work.upgrade() else {
            return;
        };
        let delay = {
            let mut work = shared.lock().unwrap();
            if work.pending.get(&session) != Some(&title) {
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
