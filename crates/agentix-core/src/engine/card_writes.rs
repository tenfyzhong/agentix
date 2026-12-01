//! One writer per logical card, shared by every Engine delivery path.
use crate::{
    ChannelAdapter, ChannelError, ChannelKind, CommandMenu, ConversationRef, InboundEnvelope,
    MessageRef, OutboundView,
};
use async_trait::async_trait;
use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use tokio_util::sync::CancellationToken;

use agentix_domain::DeliveryAttempt;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct CardWrites {
    registry: Arc<Mutex<Registry>>,
}
#[derive(Default)]
struct Registry {
    cards: HashMap<Arc<MessageRef>, Arc<Card>>,
    sweep: VecDeque<Arc<MessageRef>>,
    compacting: Option<RegistryEntries>,
    reaper: Option<tokio::task::AbortHandle>,
}
struct RegistryEntries {
    cards: HashMap<Arc<MessageRef>, Arc<Card>>,
    sweep: VecDeque<Arc<MessageRef>>,
}
impl Registry {
    fn get(&self, message: &MessageRef) -> Option<&Arc<Card>> {
        self.cards.get(message).or_else(|| {
            self.compacting
                .as_ref()
                .and_then(|old| old.cards.get(message))
        })
    }

    fn insert(&mut self, message: Arc<MessageRef>, card: Arc<Card>) {
        if let Some(old) = self.compacting.as_mut()
            && let Some(existing) = old.cards.get_mut(&message)
        {
            *existing = card;
            return;
        }
        if self.cards.insert(message.clone(), card).is_none() {
            // Include replacement aliases so compaction can visit every key.
            self.sweep.push_back(message);
        }
    }

    fn maintain(&mut self) {
        if let Some(old) = self.compacting.as_mut() {
            // Move ownership rather than clone it: idle detection must not count
            // a second index reference created by the migration itself.
            for _ in 0..256 {
                let Some(message) = old.sweep.pop_front() else {
                    break;
                };
                if let Some(card) = old.cards.remove(&message)
                    && (Arc::strong_count(&card) > 1 || card.retain.load(Ordering::SeqCst))
                {
                    self.cards.insert(message.clone(), card);
                    self.sweep.push_back(message);
                }
            }
            if old.sweep.is_empty() {
                debug_assert!(old.cards.is_empty());
                self.compacting = None;
            }
            return;
        }
        self.prune_batch(256);
        // Hysteresis avoids rebuilding small or densely populated registries.
        // Starting migration only swaps containers; no full scan or rehash here.
        let capacity = self.cards.capacity().max(self.sweep.capacity());
        if capacity >= 1024 && self.cards.len() <= capacity / 4 {
            self.compacting = Some(RegistryEntries {
                cards: std::mem::take(&mut self.cards),
                sweep: std::mem::take(&mut self.sweep),
            });
        }
    }

    fn prune(&mut self) {
        if self.sweep.len() < 256 {
            return;
        }
        self.prune_batch(8);
    }

    fn prune_batch(&mut self, budget: usize) {
        // Visit each candidate at most once per batch.
        for _ in 0..budget.min(self.sweep.len()) {
            let Some(message) = self.sweep.pop_front() else {
                break;
            };
            if let Some(card) = self.cards.get(&message) {
                if Arc::strong_count(card) == 1 && !card.retain.load(Ordering::SeqCst) {
                    self.cards.remove(&message);
                } else {
                    self.sweep.push_back(message);
                }
            }
        }
        if self.cards.is_empty() {
            // Release peak allocations after the final idle card is reclaimed.
            self.cards = HashMap::new();
            self.sweep = VecDeque::new();
        }
    }
}
impl Drop for CardWrites {
    fn drop(&mut self) {
        if let Some(reaper) = self.registry.lock().unwrap().reaper.take() {
            reaper.abort();
        }
    }
}
struct Card {
    latest: AtomicU64,
    disabled_through: AtomicU64,
    retain: AtomicBool,
    delete_retired: AtomicBool,
    state: AsyncMutex<CardState>,
}
struct CardState {
    target: Option<MessageRef>,
    pending_delete: Option<MessageRef>,
    replacement_uncertain: bool,
    replaced: bool,
    applied_revision: u64,
}
#[derive(Clone)]
pub(super) struct Revision {
    card: Arc<Card>,
    number: u64,
}
impl Revision {
    pub(super) async fn applied_target(&self) -> Option<MessageRef> {
        let state = self.card.state.lock().await;
        (self.current() && state.applied_revision == self.number)
            .then(|| state.target.clone())
            .flatten()
    }

    pub(super) fn current(&self) -> bool {
        self.card.latest.load(Ordering::SeqCst) == self.number
    }
}
impl CardWrites {
    fn ensure_reaper(&self, registry: &mut Registry) {
        if registry
            .reaper
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            return;
        }
        // Synchronous construction is supported; start on first runtime access.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let weak = Arc::downgrade(&self.registry);
        // The registry lock serializes both initial startup and replacement of a
        // finished task after its runtime shuts down. No additional hot-path lock.
        registry.reaper = Some(
            runtime
                .spawn(async move {
                    loop {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        let Some(registry) = weak.upgrade() else {
                            break;
                        };
                        registry.lock().unwrap().maintain();
                    }
                })
                .abort_handle(),
        );
    }

    fn card(&self, message: &MessageRef) -> Arc<Card> {
        let mut registry = self.registry.lock().unwrap();
        self.ensure_reaper(&mut registry);
        // Hold the requested card across pruning; hits do not allocate a cloned key.
        let existing = registry.get(message).cloned();
        registry.prune();
        if let Some(card) = existing {
            return card;
        }
        let card = Arc::new(Card {
            latest: AtomicU64::new(0),
            disabled_through: AtomicU64::new(0),
            retain: AtomicBool::new(false),
            delete_retired: AtomicBool::new(false),
            state: AsyncMutex::new(CardState {
                target: Some(message.clone()),
                pending_delete: None,
                replacement_uncertain: false,
                replaced: false,
                applied_revision: 0,
            }),
        });
        let key = Arc::new(message.clone());
        registry.insert(key, card.clone());
        card
    }

    pub(super) fn reserve(&self, message: &MessageRef) -> Revision {
        let card = self.card(message);
        let number = card.latest.fetch_add(1, Ordering::SeqCst) + 1;
        Revision { card, number }
    }

    /// Telegram live transcripts delete uncertain targets before replacing them.
    /// Old remote writes cannot affect the replacement or leave duplicate transcripts.
    pub(super) fn reserve_turn(&self, message: &MessageRef) -> Revision {
        let revision = self.reserve(message);
        if message.conversation.channel == ChannelKind::Telegram {
            revision.card.delete_retired.store(true, Ordering::SeqCst);
        }
        revision
    }

    pub(super) async fn update(
        &self,
        channel: &dyn ChannelAdapter,
        revision: &Revision,
        conversation: &ConversationRef,
        view: &OutboundView,
    ) -> Result<bool, ChannelError> {
        self.update_if(channel, revision, conversation, view, || async { true })
            .await
    }

    pub(super) async fn update_if<F, Fut>(
        &self,
        channel: &dyn ChannelAdapter,
        revision: &Revision,
        conversation: &ConversationRef,
        view: &OutboundView,
        valid: F,
    ) -> Result<bool, ChannelError>
    where
        F: Fn() -> Fut + Send + Sync,
        Fut: std::future::Future<Output = bool> + Send,
    {
        if !revision.current() {
            return Ok(false);
        }
        let mut state = revision.card.state.lock().await;
        if !revision.current() || !valid().await {
            return Ok(false);
        }
        if state.replacement_uncertain {
            return Err(ChannelError::Transport(
                "replacement card delivery is uncertain".into(),
            ));
        }
        let mut view = Cow::Borrowed(view);
        if revision.number <= revision.card.disabled_through.load(Ordering::SeqCst)
            && view.actions.iter().any(|action| !action.disabled)
        {
            for action in &mut view.to_mut().actions {
                action.disabled = true;
            }
        }
        if let Some(target) = state.target.clone() {
            let mut attempt = WriteAttempt::new(&mut state, &revision.card, false);
            let result = attempt
                .delivery
                .run_if(channel.update(conversation, &target, &view), || async {
                    valid().await && revision.current()
                })
                .await;
            attempt.finish(&result);
            let invalidated = attempt.delivery.invalidated();
            drop(attempt);
            if invalidated {
                return Ok(false);
            }
            match result {
                Ok(()) => {
                    state.applied_revision = revision.number;
                    return Ok(true);
                }
                Err(error)
                    if state.target.is_some()
                        || revision.card.delete_retired.load(Ordering::SeqCst) =>
                {
                    return Err(error);
                }
                Err(error) => tracing::warn!(%error, "card update uncertain; retiring message"),
            }
        }
        if let Some(retired) = state.pending_delete.clone() {
            // Keep the fence across cancellation, rejection, and lost delete responses.
            // No replacement may be sent until absence is acknowledged.
            let deletion = DeliveryAttempt::default();
            let result = deletion
                .run_if(channel.delete_message(&retired), || async {
                    valid().await && revision.current()
                })
                .await;
            if deletion.invalidated() {
                return Ok(false);
            }
            result?;
            state.pending_delete = None;
        }
        // Never replay an older state if its version or binding changed during I/O.
        if !revision.current() || !valid().await {
            return Ok(false);
        }
        let mut attempt = WriteAttempt::new(&mut state, &revision.card, true);
        let result = attempt
            .delivery
            .run_if(channel.send(conversation, &view), || async {
                valid().await && revision.current()
            })
            .await;
        attempt.finish(&result);
        let invalidated = attempt.delivery.invalidated();
        drop(attempt);
        if invalidated {
            return Ok(false);
        }
        let replacement = result?;
        // Register the physical replacement as the same logical card (including callbacks).
        self.registry
            .lock()
            .unwrap()
            .insert(Arc::new(replacement.clone()), revision.card.clone());
        state.target = Some(replacement);
        state.replaced = true;
        state.applied_revision = revision.number;
        state.replacement_uncertain = false;
        Ok(true)
    }

    async fn disable(
        &self,
        channel: &dyn ChannelAdapter,
        message: &MessageRef,
    ) -> Result<(), ChannelError> {
        let card = self.card(message);
        let barrier = card.latest.load(Ordering::SeqCst);
        card.disabled_through.fetch_max(barrier, Ordering::SeqCst);
        let mut state = card.state.lock().await;
        if state.applied_revision > barrier {
            return Ok(());
        }
        let Some(target) = state.target.clone() else {
            return Ok(());
        };
        let mut attempt = WriteAttempt::new(&mut state, &card, false);
        let result = attempt.delivery.run(channel.disable_actions(&target)).await;
        attempt.finish(&result);
        result
    }
}

fn definite(error: &ChannelError) -> bool {
    matches!(
        error,
        ChannelError::NotSent(_)
            | ChannelError::Rejected(_)
            | ChannelError::InvalidPayload(_)
            | ChannelError::TopicsUnsupported
    )
}

// Cancellation before dispatch must not retire a healthy target. Once dispatched,
// losing the response normally leaves a tombstone to isolate late remote writes.
// Telegram turn cards retain the retired ID only for deletion before replacement.
struct WriteAttempt<'a> {
    state: &'a mut CardState,
    retain: &'a AtomicBool,
    delete_retired: bool,
    previous: Option<MessageRef>,
    replacement: bool,
    resolved: bool,
    delivery: DeliveryAttempt,
}
impl<'a> WriteAttempt<'a> {
    fn new(state: &'a mut CardState, card: &'a Card, replacement: bool) -> Self {
        let previous = state.target.take();
        if replacement {
            state.replacement_uncertain = true;
        }
        card.retain.store(true, Ordering::SeqCst);
        Self {
            state,
            retain: &card.retain,
            delete_retired: !replacement && card.delete_retired.load(Ordering::SeqCst),
            previous,
            replacement,
            resolved: false,
            delivery: DeliveryAttempt::default(),
        }
    }
    fn restore(&mut self) {
        self.state.target = self.previous.take();
        if self.replacement {
            self.state.replacement_uncertain = false;
        }
        self.retain.store(
            self.state.replaced || self.state.target.is_none(),
            Ordering::SeqCst,
        );
    }
    fn uncertain(&mut self) {
        // A topic edit can succeed even if its acknowledgement is lost.
        // Keep the message ID so the next revision edits the same transcript.
        if self
            .previous
            .as_ref()
            .is_some_and(|message| message.conversation.topic_parts().is_some())
        {
            self.restore();
        } else if self.delete_retired {
            self.state.pending_delete = self.previous.take();
        }
    }
    fn finish<T>(&mut self, result: &Result<T, ChannelError>) {
        if result.is_ok() || result.as_ref().is_err_and(definite) {
            self.restore();
        } else {
            self.uncertain();
        }
        self.resolved = true;
    }
}
impl Drop for WriteAttempt<'_> {
    fn drop(&mut self) {
        if !self.resolved {
            if self.delivery.not_dispatched() {
                self.restore();
            } else {
                self.uncertain();
            }
        }
    }
}

pub(super) struct OrderedChannel {
    inner: Arc<dyn ChannelAdapter>,
    writes: Arc<CardWrites>,
}
impl OrderedChannel {
    pub(super) fn wrap(
        inner: Arc<dyn ChannelAdapter>,
        writes: Arc<CardWrites>,
    ) -> Arc<dyn ChannelAdapter> {
        Arc::new(Self { inner, writes })
    }
}
#[async_trait]
impl ChannelAdapter for OrderedChannel {
    fn supports_session_topics(&self, chat: &ConversationRef) -> bool {
        self.inner.supports_session_topics(chat)
    }
    fn requires_session_topics(&self, chat: &ConversationRef) -> bool {
        self.inner.requires_session_topics(chat)
    }
    fn supports_flat_session_commands(&self) -> bool {
        self.inner.supports_flat_session_commands()
    }
    async fn topic_link(&self, topic: &ConversationRef) -> Result<Option<String>, ChannelError> {
        self.inner.topic_link(topic).await
    }
    async fn create_session_topic(
        &self,
        parent: &ConversationRef,
        view: &OutboundView,
    ) -> Result<String, ChannelError> {
        self.inner.create_session_topic(parent, view).await
    }
    async fn existing_topic_root(
        &self,
        parent: &ConversationRef,
        root: &str,
    ) -> Result<Option<OutboundView>, ChannelError> {
        self.inner.existing_topic_root(parent, root).await
    }
    fn topic_root_title_matches(&self, rendered: &str, expected: &str) -> bool {
        self.inner.topic_root_title_matches(rendered, expected)
    }
    async fn recover_topic_root(
        &self,
        parent: &ConversationRef,
        receipt: &str,
    ) -> Result<Option<String>, ChannelError> {
        self.inner.recover_topic_root(parent, receipt).await
    }
    async fn register_session_topic(&self, topic: &ConversationRef) {
        self.inner.register_session_topic(topic).await;
    }
    fn kind(&self) -> ChannelKind {
        self.inner.kind()
    }
    fn streaming_update_interval(&self) -> Duration {
        self.inner.streaming_update_interval()
    }
    async fn prepare_connection(&self) -> Result<(), ChannelError> {
        self.inner.prepare_connection().await
    }
    async fn apply_connection_settings(&self) -> Result<(), ChannelError> {
        self.inner.apply_connection_settings().await
    }
    async fn replace_owners(&self, owners: &[String]) {
        self.inner.replace_owners(owners).await;
    }
    async fn identity(&self) -> Result<Option<String>, ChannelError> {
        self.inner.identity().await
    }
    async fn run(
        &self,
        inbound: mpsc::Sender<InboundEnvelope>,
        shutdown: CancellationToken,
    ) -> Result<(), ChannelError> {
        self.inner.run(inbound, shutdown).await
    }
    async fn send(
        &self,
        conversation: &ConversationRef,
        view: &OutboundView,
    ) -> Result<MessageRef, ChannelError> {
        self.inner.send(conversation, view).await
    }
    async fn update(
        &self,
        conversation: &ConversationRef,
        message: &MessageRef,
        view: &OutboundView,
    ) -> Result<(), ChannelError> {
        let revision = self.writes.reserve(message);
        self.writes
            .update(self.inner.as_ref(), &revision, conversation, view)
            .await
            .map(|_| ())
    }
    async fn disable_actions(&self, message: &MessageRef) -> Result<(), ChannelError> {
        self.writes.disable(self.inner.as_ref(), message).await
    }
    fn supports_command_menu_sync(&self) -> bool {
        self.inner.supports_command_menu_sync()
    }
    async fn sync_command_menu(
        &self,
        conversation: &ConversationRef,
        menu: &CommandMenu,
    ) -> Result<(), ChannelError> {
        self.inner.sync_command_menu(conversation, menu).await
    }
    async fn set_command_menu(
        &self,
        conversation: &ConversationRef,
        menu: &CommandMenu,
    ) -> Result<(), ChannelError> {
        self.inner.set_command_menu(conversation, menu).await
    }
}
