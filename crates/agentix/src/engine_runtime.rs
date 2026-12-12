//! Bounded Engine admission and owned workers. No remote I/O runs on admission.
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Weak},
    time::Duration,
};

use agentix_core::{
    AgentAdapter, AgentError, ChannelKind, ConversationRef, DispatchId, DispatchQueue, Engine,
    EngineError, EngineWork, InboundEnvelope, SessionId,
};
use tokio::{
    sync::{broadcast, mpsc, watch},
    task::{Id, JoinError, JoinSet},
};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

const CAPACITY: usize = 256;
const CONCURRENCY: usize = 32;
const CONVERSATION_CAPACITY: usize = 16;
const SHUTDOWN_GRACE: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Refresh {
    Working(SessionId, String),
    TaskBoard,
    SessionSwitch(agentix_core::ConversationRef),
}

struct Worker {
    dispatch: DispatchId,
    refresh: Option<Refresh>,
    inbound: Option<(ConversationRef, String)>,
}

// The Engine can outlive this runtime (for example during shutdown or tests).
// Optional readers must stop even when this future is aborted before cleanup.
struct InputRecoveryOwner(watch::Receiver<Arc<Engine>>);

impl Drop for InputRecoveryOwner {
    fn drop(&mut self) {
        self.0.borrow().cancel_input_recovery();
        self.0.borrow().cancel_background_completions();
        self.0.borrow().abort_pending_prompts();
    }
}

pub async fn run_engine_loop(
    engine: Arc<Engine>,
    agent: Arc<dyn AgentAdapter>,
    inbound: mpsc::Receiver<InboundEnvelope>,
    shutdown: CancellationToken,
) {
    let (_configuration, snapshots) = watch::channel(engine);
    run_engine_loop_with_config(snapshots, agent, inbound, shutdown).await;
}

/// Switch settings without replacing admission queues, workers or unchanged subscriptions.
#[allow(clippy::too_many_lines)]
pub async fn run_engine_loop_with_config(
    mut snapshots: watch::Receiver<Arc<Engine>>,
    mut agent: Arc<dyn AgentAdapter>,
    mut inbound: mpsc::Receiver<InboundEnvelope>,
    shutdown: CancellationToken,
) {
    let _input_recovery_owner = InputRecoveryOwner(snapshots.clone());
    let notification_shutdown = shutdown.child_token();
    let notifications = AbortOnDropHandle::new(tokio::spawn(super::notification_runtime::run(
        snapshots.clone(),
        notification_shutdown.clone(),
    )));
    let source_snapshots = snapshots.clone();
    let delivery_observer = AbortOnDropHandle::new(tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let source_engine = source_snapshots.borrow().clone();
            if let Err(error) = source_engine.observe_delivery_state().await {
                tracing::warn!(%error, "delivery state observation failed");
            }
        }
    }));
    let mut events = agent.subscribe();
    let mut working_interval = tokio::time::interval(Duration::from_secs(1));
    working_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    working_interval.tick().await;
    let mut pool = EngineWorkers::new();
    let mut observed_turns = agentix_metrics::Turns::new(agentix_metrics::global().clone());
    let mut telemetry = tokio::time::interval(Duration::from_secs(30));
    telemetry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let (mut inbound_open, mut events_open) = (true, true);
    let mut configuration_open = true;
    let mut recover_pending = false;
    let mut watched_engine = Weak::new();
    let mut topic_watches = None;
    loop {
        let engine = snapshots.borrow_and_update().clone();
        let next_agent = engine.agent_adapter();
        if !Arc::ptr_eq(&agent, &next_agent) {
            events = next_agent.subscribe();
            agent = next_agent;
            events_open = true;
            recover_pending = true;
        }
        if recover_pending && !pool.queue.is_full() {
            pool.queue
                .try_push(EngineWork::Recover)
                .expect("recovery capacity");
            recover_pending = false;
        }
        if shutdown.is_cancelled() {
            break;
        }
        if !std::ptr::eq(watched_engine.as_ptr(), Arc::as_ptr(&engine)) {
            watched_engine = Arc::downgrade(&engine);
            // Subscribe first: a restored watch can immediately emit a genuine resume.
            let engine = engine.clone();
            topic_watches = Some(AbortOnDropHandle::new(tokio::spawn(async move {
                if let Err(error) = engine.watch_saved_topic_lifecycles().await {
                    tracing::warn!(%error, "failed to restore session topic lifecycle watches");
                }
            })));
        }
        pool.start_ready(&engine, &shutdown).await;
        if !inbound_open && !events_open && pool.queue.is_empty() {
            break;
        }
        tokio::select! {
            () = shutdown.cancelled() => break,
            changed = snapshots.changed(), if configuration_open => {
                configuration_open = changed.is_ok();
            }
            _ = telemetry.tick() => {
                let stats=pool.queue.statistics();stats.record("engine");
                agentix_metrics::global().queue(agentix_metrics::Queue::Engine, stats.pending, stats.active, CAPACITY, stats.oldest_pending);
            },
            completed = pool.workers.join_next_with_id(), if !pool.workers.is_empty() => {
                let completed = completed.expect("an active worker");
                let failed = completed.is_err();
                pool.retire(&engine, completed).await;
                if failed {
                    // A panic can leave an application transition incomplete.
                    // Stop the service rather than continue with uncertain state.
                    shutdown.cancel();
                    break;
                }
            }
            _ = working_interval.tick() => pool.schedule_refreshes(&engine).await,
            envelope = inbound.recv(), if inbound_open && !pool.queue.is_full() => {
                match envelope {
                    Some(envelope) => if let Err(error) = pool.admit_inbound(&engine, envelope).await {
                        tracing::error!(%error, "failed to persist inbound admission outcome");
                        shutdown.cancel();
                    },
                    None => inbound_open = false,
                }
            }

            work = engine.next_pending_prompt(), if !pool.queue.is_full() => {
                pool.queue.try_push(work).expect("pending prompt capacity");
            }
            work = engine.next_input_recovery(), if !pool.queue.is_full() => {
                pool.queue.try_push(work).expect("input recovery capacity");
            }
            event = events.recv(), if events_open && !pool.queue.is_full() => match event {
                Ok(event) => {
                    observe_agent_event(&event, &mut observed_turns);
                    pool.queue.try_push(EngineWork::Event(event)).expect("event capacity");
                },
                Err(broadcast::error::RecvError::Lagged(count)) => {
                    agentix_metrics::global().event(agentix_metrics::Event::AgentLag, count);
                    tracing::warn!(count, "agent event consumer lagged");
                    pool.queue.try_push(EngineWork::Recover).expect("recovery capacity");
                }
                Err(broadcast::error::RecvError::Closed) => events_open = false,
            }
        }
    }
    drop(topic_watches);
    let engine = snapshots.borrow().clone();
    let stage_started = std::time::Instant::now();
    engine.cancel_input_recovery();
    engine.cancel_background_completions();
    if let Err(error) = engine.cancel_pending_prompts().await {
        tracing::error!(%error, "failed to fence pending inputs at shutdown");
    }
    trace_shutdown_stage("pending input fencing", stage_started);
    let stage_started = std::time::Instant::now();
    delivery_observer.abort();
    let _ = delivery_observer.await;
    notification_shutdown.cancel();
    let _ = notifications.await;
    trace_shutdown_stage("background task joins", stage_started);
    // Admission has stopped, so no lane needs to be released until every
    // worker has settled. Bound only the host wait, not durable retirement:
    // cancelling retire() can lose a fence after removing its worker metadata.
    pool.shutdown(&engine, SHUTDOWN_GRACE).await;
}

fn trace_shutdown_stage(stage: &'static str, started: std::time::Instant) {
    tracing::debug!(
        stage,
        elapsed_ms = started.elapsed().as_secs_f64() * 1000.0,
        "Engine shutdown stage completed"
    );
}

/// Join acknowledged work within one grace period, then cancel and join the
/// remainder. Return every outcome so mandatory retirement cannot be cancelled
/// by the host acknowledgement deadline. At most CONCURRENCY outcomes are held.
async fn stop_workers(
    workers: &mut JoinSet<()>,
    grace: Duration,
) -> Vec<Result<(Id, ()), JoinError>> {
    let stage_started = std::time::Instant::now();
    let mut completed = Vec::with_capacity(workers.len());
    let drained = tokio::time::timeout(grace, async {
        while let Some(result) = workers.join_next_with_id().await {
            completed.push(result);
        }
    })
    .await;
    trace_shutdown_stage("worker grace", stage_started);
    if drained.is_err() {
        tracing::warn!(
            remaining = workers.len(),
            "Engine worker shutdown grace expired"
        );
    }
    let stage_started = std::time::Instant::now();
    workers.abort_all();
    while let Some(result) = workers.join_next_with_id().await {
        completed.push(result);
    }
    trace_shutdown_stage("cancelled worker joins", stage_started);
    completed
}

/// Persist and detach local state before attempting bounded IM shutdown effects.
pub async fn shutdown_engine(engine: Arc<Engine>, grace: Duration) -> Result<usize, EngineError> {
    let notifications = engine.prepare_shutdown_notifications().await?;
    Ok(notify_shutdown(engine, notifications, grace).await)
}

/// Deliver shutdown effects within one shared deadline. All local state has
/// already been persisted and detached before these best-effort calls begin.
async fn notify_shutdown(
    engine: Arc<Engine>,
    notifications: Vec<agentix_core::ShutdownNotification>,
    grace: Duration,
) -> usize {
    let mut pending = notifications.into_iter();
    let mut workers = JoinSet::new();
    let mut notified = 0;
    let _ = tokio::time::timeout(grace, async {
        loop {
            while workers.len() < CONCURRENCY
                && let Some(notification) = pending.next()
            {
                let engine = engine.clone();
                workers.spawn(async move { engine.send_shutdown_notification(notification).await });
            }
            let Some(completed) = workers.join_next().await else {
                break;
            };
            match completed {
                Ok(Ok(true)) => notified += 1,
                Ok(Ok(false)) => {}
                Ok(Err(error)) => {
                    tracing::warn!(%error, "failed to notify IM conversation during shutdown");
                }
                Err(error) => tracing::warn!(%error, "shutdown notification worker failed"),
            }
        }
    })
    .await;
    if !workers.is_empty() {
        tracing::warn!(
            remaining = workers.len() + pending.len(),
            "IM shutdown notification deadline reached"
        );
    }
    workers.shutdown().await;
    notified
}

struct EngineWorkers {
    queue: DispatchQueue<agentix_core::EngineResource, EngineWork>,
    workers: JoinSet<()>,
    active: HashMap<Id, Worker>,
    refreshes: HashSet<Refresh>,
    working_cursor: usize,
    inbound_counts: HashMap<ConversationRef, usize>,
    inbound_ids: HashMap<(ChannelKind, String), Option<agentix_metrics::Guard>>,
    overloaded: u64,
}

impl EngineWorkers {
    fn new() -> Self {
        Self {
            queue: DispatchQueue::new(CAPACITY, CONCURRENCY),
            workers: JoinSet::new(),
            active: HashMap::new(),
            refreshes: HashSet::new(),
            working_cursor: 0,
            inbound_counts: HashMap::new(),
            inbound_ids: HashMap::new(),
            overloaded: 0,
        }
    }

    async fn shutdown(&mut self, engine: &Engine, grace: Duration) {
        let completed = stop_workers(&mut self.workers, grace).await;
        let stage_started = std::time::Instant::now();
        for result in completed {
            self.retire(engine, result).await;
        }
        trace_shutdown_stage("worker retirement and fencing", stage_started);
    }

    async fn admit_inbound(
        &mut self,
        engine: &Engine,
        envelope: InboundEnvelope,
    ) -> Result<(), EngineError> {
        let id = (envelope.conversation.channel, envelope.event_id.clone());
        if self.inbound_ids.contains_key(&id) {
            return Ok(());
        }
        let inbound = agentix_metrics::global().start(match envelope.conversation.channel {
            ChannelKind::Telegram => agentix_metrics::Operation::TelegramInbound,
            ChannelKind::Feishu => agentix_metrics::Operation::FeishuInbound,
            ChannelKind::Slack => agentix_metrics::Operation::SlackInbound,
        });
        agentix_metrics::global().event(
            match envelope.conversation.channel {
                ChannelKind::Telegram => agentix_metrics::Event::TelegramInbound,
                ChannelKind::Feishu => agentix_metrics::Event::FeishuInbound,
                ChannelKind::Slack => agentix_metrics::Event::SlackInbound,
            },
            1,
        );
        if self
            .inbound_counts
            .get(&envelope.conversation)
            .copied()
            .unwrap_or(0)
            >= CONVERSATION_CAPACITY
        {
            let rejection = engine
                .reject_overloaded(&envelope, CONVERSATION_CAPACITY)
                .await;
            inbound.finish(agentix_metrics::Outcome::Error);
            if rejection? {
                self.overloaded = self.overloaded.saturating_add(1);
                agentix_metrics::global().event(agentix_metrics::Event::EngineRejected, 1);
                tracing::debug!(target: "agentix::telemetry", runtime = "engine",
                    overloaded = self.overloaded, "conversation admission rejected");
            }
            return Ok(());
        }
        *self
            .inbound_counts
            .entry(envelope.conversation.clone())
            .or_default() += 1;
        self.inbound_ids.insert(id, Some(inbound));
        self.queue
            .try_push(EngineWork::Inbound(envelope))
            .expect("inbound capacity");
        Ok(())
    }

    async fn start_ready(&mut self, engine: &Arc<Engine>, shutdown: &CancellationToken) {
        if shutdown.is_cancelled() || !self.queue.needs_routing() {
            return;
        }
        let snapshot = engine.dispatch_snapshot().await;
        while !shutdown.is_cancelled()
            && let Some(job) = self.queue.next_ready(|work| snapshot.scope(work))
        {
            let refresh = match &job.work {
                EngineWork::Working { session, turn } => {
                    Some(Refresh::Working(session.clone(), turn.clone()))
                }
                EngineWork::TaskBoard => Some(Refresh::TaskBoard),
                EngineWork::SessionSwitch(conversation) => {
                    Some(Refresh::SessionSwitch(conversation.clone()))
                }
                _ => None,
            };
            let inbound = match &job.work {
                EngineWork::Inbound(envelope) => {
                    Some((envelope.conversation.clone(), envelope.event_id.clone()))
                }
                _ => None,
            };
            // Keep the deduplication key until retirement, including after worker cancellation.
            let inbound_metric = inbound
                .as_ref()
                .filter(|_| agentix_metrics::global().enabled())
                .and_then(|(conversation, id)| {
                    self.inbound_ids
                        .get_mut(&(conversation.channel, id.clone()))
                        .and_then(Option::take)
                });
            let engine = engine.clone();
            let handle = self.workers.spawn(async move {
                let started = std::time::Instant::now();
                let description = match &job.work {
                    EngineWork::Inbound(_) => "inbound IM request failed",
                    EngineWork::Event(_) => "agent event failed",
                    EngineWork::InputRecovered(_) => "input recovery failed",
                    EngineWork::CardDelivered(_) => "pending card delivery failed",
                    EngineWork::PromptAcknowledged(_) => "input confirmation failed",
                    EngineWork::QueuedInput(_) => "queued input failed",
                    EngineWork::Reattachment(_) => "session reattachment failed",
                    EngineWork::Working { .. } => "working state refresh failed",
                    EngineWork::Recover => "failed to recover after agent event loss",
                    EngineWork::TaskBoard => "task board refresh failed",
                    EngineWork::SessionSwitch(_) => "session switch refresh failed",
                };
                // Stream fragments already have queue bookkeeping; avoid per-fragment timing.
                let metric = (!matches!(&job.work, EngineWork::Event(agentix_core::AgentEvent::AgentMessageDelta { .. })))
                    .then(|| agentix_metrics::global().start(agentix_metrics::Operation::Engine));
                let result = engine.execute_work(job.work).await;
                if let Some(metric) = metric { metric.result(&result); }
                if let Some(metric) = inbound_metric { metric.result(&result); }
                if let Err(error) = result {
                    if is_empty_rollout_metadata_error(&error) {
                        tracing::debug!(%error, description);
                    } else {
                        tracing::warn!(%error, description);
                    }
                }
                tracing::debug!(target: "agentix::telemetry", runtime = "engine", operation = description,
                    wait_ms = job.queued_for.as_secs_f64() * 1000.0,
                    execution_ms = started.elapsed().as_secs_f64() * 1000.0, "dispatch completed");
            });
            self.active.insert(
                handle.id(),
                Worker {
                    dispatch: job.id,
                    refresh,
                    inbound,
                },
            );
        }
    }

    async fn schedule_refreshes(&mut self, engine: &Engine) {
        if let Ok(conversations) = engine.session_switch_conversations().await {
            for conversation in conversations {
                if !self.queue.is_full()
                    && self
                        .refreshes
                        .insert(Refresh::SessionSwitch(conversation.clone()))
                {
                    self.queue
                        .try_push(EngineWork::SessionSwitch(conversation))
                        .expect("maintenance capacity");
                }
            }
        }
        if !self.queue.is_full() && self.refreshes.insert(Refresh::TaskBoard) {
            self.queue
                .try_push(EngineWork::TaskBoard)
                .expect("maintenance capacity");
        }
        let mut turns = engine.working_turns().await;
        // Stable round-robin admission prevents a large active set from
        // starving later sessions when only part of it fits in the queue.
        turns.sort_by(|a, b| (a.0.as_str(), &a.1).cmp(&(b.0.as_str(), &b.1)));
        let count = turns.len();
        if count > 0 {
            turns.rotate_left(self.working_cursor % count);
            for (session, turn) in turns {
                if self.queue.is_full() {
                    break;
                }
                self.working_cursor = (self.working_cursor + 1) % count;
                if self
                    .refreshes
                    .insert(Refresh::Working(session.clone(), turn.clone()))
                {
                    self.queue
                        .try_push(EngineWork::Working { session, turn })
                        .expect("maintenance capacity");
                }
            }
        }
    }

    async fn retire(&mut self, engine: &Engine, completed: Result<(Id, ()), JoinError>) {
        let (id, failed) = match completed {
            Ok((id, ())) => (id, false),
            Err(error) => {
                tracing::warn!(%error, "Engine worker stopped before completing");
                (error.id(), true)
            }
        };
        if let Some(worker) = self.active.remove(&id) {
            self.queue.finish(worker.dispatch);
            if let Some(refresh) = worker.refresh {
                self.refreshes.remove(&refresh);
            }
            if let Some((conversation, event_id)) = worker.inbound {
                self.inbound_ids
                    .remove(&(conversation.channel, event_id.clone()));
                let count = self
                    .inbound_counts
                    .get_mut(&conversation)
                    .expect("admitted conversation");
                *count -= 1;
                if *count == 0 {
                    self.inbound_counts.remove(&conversation);
                }
                if !failed {
                    return;
                }
                if let Err(error) = engine.fence_inbound(conversation.channel, &event_id).await {
                    tracing::error!(%error, %event_id, "failed to fence an interrupted inbound request");
                } else {
                    tracing::warn!(%event_id, "interrupted inbound request has an uncertain result; automatic replay is disabled");
                }
            }
        }
    }
}

fn is_empty_rollout_metadata_error(error: &EngineError) -> bool {
    matches!(
        error,
        EngineError::Agent(AgentError::Rejected(message))
            if message.contains("failed to read session metadata")
                && message.contains("rollout at ")
                && message.ends_with(" is empty")
    )
}

#[cfg(test)]
mod tests {
    use agentix_core::{AgentError, EngineError};
    struct UnusedAgent;

    #[tokio::test]
    async fn request_latency_counts_each_admitted_message_once() {
        use super::*;
        let metrics = agentix_metrics::Metrics::new(agentix_metrics::Service::Agentix, "test");
        agentix_metrics::install(metrics.clone()).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let state = agentix_core::SqliteState::open(&directory.path().join("state.db"))
            .await
            .unwrap();
        let engine = Arc::new(Engine::new(Arc::new(UnusedAgent), state, vec![]));
        let mut pool = EngineWorkers::new();
        for channel in [
            ChannelKind::Telegram,
            ChannelKind::Feishu,
            ChannelKind::Slack,
        ] {
            for _ in 0..2 {
                pool.admit_inbound(
                    &engine,
                    InboundEnvelope::text(
                        "id",
                        ConversationRef::new(channel, "private"),
                        "owner",
                        "/help",
                    ),
                )
                .await
                .unwrap();
            }
        }
        pool.start_ready(&engine, &CancellationToken::new()).await;
        while let Some(result) = pool.workers.join_next().await {
            result.unwrap();
        }
        let text = metrics.encode().unwrap();
        for channel in ["telegram", "feishu", "slack"] {
            assert!(
                text.contains(&format!(
                    r#"duration_seconds_count{{component="{channel}",operation="inbound"}} 1"#
                )),
                "{text}"
            );
        }
    }

    #[async_trait::async_trait]
    impl agentix_core::AgentAdapter for UnusedAgent {
        fn display_name(&self) -> &'static str {
            "unused"
        }
        async fn list_sessions(
            &self,
            _: Option<String>,
            _: u32,
        ) -> Result<agentix_core::SessionPage, AgentError> {
            unreachable!()
        }
        async fn read_history(
            &self,
            _: &agentix_core::SessionId,
            _: Option<String>,
            _: u32,
        ) -> Result<agentix_core::HistoryPage, AgentError> {
            unreachable!()
        }
        async fn attach(&self, _: &agentix_core::SessionId) -> Result<(), AgentError> {
            unreachable!()
        }
        async fn unsubscribe(&self, _: &agentix_core::SessionId) -> Result<(), AgentError> {
            unreachable!()
        }
        async fn start_turn(
            &self,
            _: &agentix_core::SessionId,
            _: &str,
        ) -> Result<String, AgentError> {
            unreachable!()
        }
        async fn steer(
            &self,
            _: &agentix_core::SessionId,
            _: &str,
            _: &str,
        ) -> Result<String, AgentError> {
            unreachable!()
        }
        async fn interrupt(&self, _: &agentix_core::SessionId, _: &str) -> Result<(), AgentError> {
            unreachable!()
        }
        async fn resolve_interaction(
            &self,
            _: agentix_core::InteractionDecision,
        ) -> Result<(), AgentError> {
            unreachable!()
        }
        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<agentix_core::AgentEvent> {
            unreachable!()
        }
        fn generation(&self) -> u64 {
            0
        }
    }

    #[tokio::test(start_paused = true)]
    async fn worker_shutdown_bounds_host_wait_and_retains_all_retirement_outcomes() {
        use tokio::task::JoinSet;
        use tokio_util::sync::CancellationToken;

        let mut workers = JoinSet::new();
        let started = CancellationToken::new();
        let dropped = CancellationToken::new();
        let blocked = workers.spawn({
            let started = started.clone();
            let dropped = dropped.clone();
            async move {
                let _lifetime = dropped.drop_guard();
                started.cancel();
                std::future::pending::<()>().await;
            }
        });
        let acknowledged = workers.spawn(async {});
        started.cancelled().await;
        let before = tokio::time::Instant::now();
        let completed = super::stop_workers(&mut workers, super::SHUTDOWN_GRACE).await;
        assert_eq!(before.elapsed(), super::SHUTDOWN_GRACE);
        assert!(workers.is_empty());
        assert!(dropped.is_cancelled(), "host request outlived shutdown");
        assert_eq!(completed.len(), 2);
        assert!(
            completed
                .iter()
                .any(|result| matches!(result, Ok((id, ())) if *id == acknowledged.id()))
        );
        assert!(completed.iter().any(|result| matches!(result, Err(error) if error.id() == blocked.id() && error.is_cancelled())));
    }

    #[tokio::test]
    async fn shutdown_does_not_cancel_durable_retirement_when_host_grace_expires() {
        use std::{sync::Arc, task::Poll};

        use agentix_core::{
            ChannelKind, ConversationRef, DispatchScope, Engine, EngineWork, SqliteState,
        };
        use sqlx::Connection;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.sqlite3");
        let state = SqliteState::open(&path).await.unwrap();
        let engine = Engine::new(Arc::new(UnusedAgent), state.clone(), vec![]);
        let conversation = ConversationRef::new(ChannelKind::Telegram, "shutdown");
        assert!(
            state
                .claim_event(conversation.channel, "interrupted")
                .await
                .unwrap()
        );
        let mut lock = sqlx::SqliteConnection::connect_with(
            &sqlx::sqlite::SqliteConnectOptions::new().filename(&path),
        )
        .await
        .unwrap();
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut lock)
            .await
            .unwrap();

        let mut pool = super::EngineWorkers::new();
        pool.queue.try_push(EngineWork::Recover).unwrap();
        let job = pool.queue.next_ready(|_| DispatchScope::Global).unwrap();
        let worker = pool.workers.spawn(std::future::pending());
        pool.active.insert(
            worker.id(),
            super::Worker {
                dispatch: job.id,
                refresh: None,
                inbound: Some((conversation.clone(), "interrupted".into())),
            },
        );
        pool.inbound_counts.insert(conversation.clone(), 1);
        pool.inbound_ids
            .insert((conversation.channel, "interrupted".into()), None);
        worker.abort();
        while !worker.is_finished() {
            tokio::task::yield_now().await;
        }

        // SQLite is deliberately stalled independently of the host deadline.
        // Poll once before advancing, so retirement has consumed the worker.
        tokio::time::pause();
        {
            let shutdown = pool.shutdown(&engine, super::SHUTDOWN_GRACE);
            tokio::pin!(shutdown);
            assert!(matches!(futures_util::poll!(&mut shutdown), Poll::Pending));
            tokio::time::advance(super::SHUTDOWN_GRACE + std::time::Duration::from_millis(1)).await;
            assert!(
                matches!(futures_util::poll!(&mut shutdown), Poll::Pending),
                "host deadline cancelled mandatory durable retirement"
            );
            tokio::time::resume();
            sqlx::query("ROLLBACK").execute(&mut lock).await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(30), &mut shutdown)
                .await
                .unwrap();
        }
        assert_eq!(state.uncertain_event_count().await.unwrap(), 1);
        drop(lock);
        drop(engine);
        drop(state);
        let reopened = SqliteState::open(&path).await.unwrap();
        assert_eq!(reopened.uncertain_event_count().await.unwrap(), 1);
    }

    #[test]
    fn empty_rollout_metadata_errors_are_low_priority() {
        let empty = EngineError::Agent(AgentError::Rejected(
            "-32603: failed to read thread: thread-store internal error: failed to read session metadata /tmp/rollout.jsonl: rollout at /tmp/rollout.jsonl is empty".into(),
        ));
        let other = EngineError::Agent(AgentError::Rejected(
            "-32603: database connection failed".into(),
        ));

        assert!(super::is_empty_rollout_metadata_error(&empty));
        assert!(!super::is_empty_rollout_metadata_error(&other));
    }
}

#[cfg(test)]
mod application_metrics_tests {
    use super::*;
    #[test]
    fn event_observation_records_one_turn_and_ignores_duplicate_output() {
        let metrics = agentix_metrics::Metrics::new(agentix_metrics::Service::Agentix, "test");
        let mut turns = agentix_metrics::Turns::new(metrics.clone());
        let event = agentix_core::AgentEvent::TurnStarted {
            session_id: "pi:private".into(),
            turn_id: "turn".into(),
        };
        observe_agent_event(&event, &mut turns);
        let delta = agentix_core::AgentEvent::AgentMessageDelta {
            session_id: "pi:private".into(),
            turn_id: "turn".into(),
            item_id: "item".into(),
            delta: "secret".into(),
        };
        observe_agent_event(&delta, &mut turns);
        observe_agent_event(&delta, &mut turns);
        observe_agent_event(
            &agentix_core::AgentEvent::TurnCompleted {
                session_id: "pi:private".into(),
                turn_id: "turn".into(),
                status: agentix_core::TurnStatus::Completed,
                error: None,
            },
            &mut turns,
        );
        let text = metrics.encode().unwrap();
        assert!(text.contains("component=\"pi\",operation=\"turn\",outcome=\"success\"} 1"));
        assert!(
            text.contains("component=\"pi\",operation=\"first_output\",outcome=\"success\"} 1")
        );
        assert!(!text.contains("private"));
        assert!(!text.contains("secret"));
    }
}

fn observe_agent_event(event: &agentix_core::AgentEvent, turns: &mut agentix_metrics::Turns) {
    use agentix_core::{AgentEvent, TurnStatus};
    match event {
        AgentEvent::TurnStarted {
            session_id,
            turn_id,
        } => turns.started(session_id, turn_id),
        AgentEvent::AgentMessageDelta {
            session_id,
            turn_id,
            delta,
            ..
        } if !delta.is_empty() => turns.output(session_id, turn_id),
        AgentEvent::TurnCompleted {
            session_id,
            turn_id,
            status,
            ..
        } => turns.completed(
            session_id,
            turn_id,
            match status {
                TurnStatus::Completed => agentix_metrics::Outcome::Success,
                TurnStatus::Interrupted => agentix_metrics::Outcome::Cancelled,
                _ => agentix_metrics::Outcome::Error,
            },
        ),
        AgentEvent::Disconnected { .. } => turns.disconnected("codex"),
        _ => {}
    }
}
