//! Retry an unavailable backend without holding up other configured runtimes.
use crate::registry::BackendSubscriptionStart;
use crate::{
    AgentAdapter, AgentError, AgentEvent, AgentKind, HistoryPage, InteractionDecision,
    MultiplexerMutation, MultiplexerMutationResult, MultiplexerSnapshot, QueuedPrompt,
    QueuedPromptPort, SessionCommand, SessionCommandResult, SessionControlPort, SessionId,
    SessionPage, WorkspaceRuntimePort,
};
use async_trait::async_trait;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::broadcast;

pub struct DeferredAgent {
    name: &'static str,
    directory: String,
    connected: Arc<RwLock<Option<Arc<dyn AgentAdapter>>>>,
    events: broadcast::Sender<AgentEvent>,
    subscription_start: Arc<Mutex<BackendSubscriptionStart>>,
    task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    terminal_enabled: Arc<std::sync::atomic::AtomicBool>,
    lifecycle_watches: Arc<Mutex<HashMap<SessionId, bool>>>,
}
impl DeferredAgent {
    pub fn new<F, Fut>(name: &'static str, directory: String, factory: F) -> Self
    where
        F: Fn() -> Fut + Send + 'static,
        Fut: Future<Output = Result<Arc<dyn AgentAdapter>, AgentError>> + Send,
    {
        Self::with_event_gate(name, directory, factory, false)
    }

    /// Preserve the Codex startup journal until the downstream relay subscribes.
    pub fn new_for_kind<F, Fut>(kind: AgentKind, directory: String, factory: F) -> Self
    where
        F: Fn() -> Fut + Send + 'static,
        Fut: Future<Output = Result<Arc<dyn AgentAdapter>, AgentError>> + Send,
    {
        Self::with_event_gate(
            kind.display_name(),
            directory,
            factory,
            kind == AgentKind::Codex,
        )
    }

    fn with_event_gate<F, Fut>(
        name: &'static str,
        directory: String,
        factory: F,
        wait_for_subscriber: bool,
    ) -> Self
    where
        F: Fn() -> Fut + Send + 'static,
        Fut: Future<Output = Result<Arc<dyn AgentAdapter>, AgentError>> + Send,
    {
        let subscription_start = Arc::new(Mutex::new(BackendSubscriptionStart::new(
            wait_for_subscriber,
        )));
        let startup = subscription_start.clone();
        let connected = Arc::new(RwLock::new(None));
        let (events, _) = broadcast::channel(1024);
        let target = connected.clone();
        let output = events.clone();
        let terminal_enabled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let enable = terminal_enabled.clone();
        let lifecycle_watches = Arc::<Mutex<HashMap<SessionId, bool>>>::default();
        let watches = lifecycle_watches.clone();
        let task = tokio::spawn(async move {
            loop {
                match factory().await {
                    Ok(agent) => {
                        if enable.load(std::sync::atomic::Ordering::Acquire) {
                            agent.enable_terminal_interactions();
                        }
                        let source = {
                            let mut startup = startup.lock().expect("backend subscription lock");
                            let source = startup.source_for(&agent);
                            // Make the backend available for restoring stored bindings
                            // even when its event subscriber is still pending.
                            *target.write().expect("backend lock") = Some(agent.clone());
                            source
                        };
                        let Some(mut source) = source.into_receiver().await else {
                            return;
                        };
                        let saved_watches = watches.lock().expect("lifecycle watch lock").clone();
                        for (session, exited) in saved_watches {
                            agent.watch_session_lifecycle(&session, exited).await;
                        }
                        let _ = output.send(AgentEvent::Connected { generation: 1 });
                        loop {
                            match source.recv().await {
                                Ok(event) => {
                                    let lifecycle = match &event {
                                        AgentEvent::SessionExited { session_id } => {
                                            Some((session_id, true))
                                        }
                                        AgentEvent::SessionResumed { session_id } => {
                                            Some((session_id, false))
                                        }
                                        _ => None,
                                    };
                                    if let Some((session, exited)) = lifecycle
                                        && let Some(watched) = watches
                                            .lock()
                                            .expect("lifecycle watch lock")
                                            .get_mut(&SessionId::new(session))
                                    {
                                        *watched = exited;
                                    }
                                    let _ = output.send(event);
                                }
                                Err(broadcast::error::RecvError::Lagged(_)) => {
                                    let _ = output.send(AgentEvent::Disconnected {
                                        generation: 1,
                                        reason: "backend event stream lagged".into(),
                                    });
                                }
                                Err(broadcast::error::RecvError::Closed) => break,
                            }
                        }
                        *target.write().expect("backend lock") = None;
                    }
                    Err(error) => {
                        tracing::warn!(%error, backend = name, "backend unavailable; retrying");
                    }
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
        Self {
            name,
            directory,
            connected,
            events,
            subscription_start,
            task: tokio::sync::Mutex::new(Some(task)),
            terminal_enabled,
            lifecycle_watches,
        }
    }
    fn agent(&self) -> Result<Arc<dyn AgentAdapter>, AgentError> {
        self.connected
            .read()
            .expect("backend lock")
            .clone()
            .ok_or_else(|| AgentError::Unavailable(format!("{} is reconnecting", self.name)))
    }
}
impl Drop for DeferredAgent {
    fn drop(&mut self) {
        if let Some(task) = self.task.get_mut() {
            task.abort();
        }
    }
}
fn unsupported() -> AgentError {
    AgentError::Rejected("backend capability is unavailable".into())
}
#[async_trait]
impl AgentAdapter for DeferredAgent {
    fn enable_terminal_interactions(&self) {
        self.terminal_enabled
            .store(true, std::sync::atomic::Ordering::Release);
        if let Ok(agent) = self.agent() {
            agent.enable_terminal_interactions();
        }
    }
    async fn terminal_interaction_target(
        &self,
        session: &SessionId,
    ) -> Option<crate::TerminalInteractionTarget> {
        self.agent()
            .ok()?
            .terminal_interaction_target(session)
            .await
    }
    async fn shutdown(&self) -> Result<(), AgentError> {
        // Stop connection attempts before reading the final connected backend.
        // Keep the join handle in the mutex across await so cancellation is safe.
        let mut task = self.task.lock().await;
        if let Some(handle) = task.as_mut() {
            handle.abort();
            let _ = handle.await;
            task.take();
        }
        let agent = self.connected.read().expect("backend lock").clone();
        if let Some(agent) = agent {
            agent.shutdown().await?;
        }
        Ok(())
    }

    fn display_name(&self) -> &'static str {
        self.name
    }
    fn generation(&self) -> u64 {
        1
    }
    fn subscribe(&self) -> broadcast::Receiver<AgentEvent> {
        let subscriber = self.events.subscribe();
        self.subscription_start
            .lock()
            .expect("backend subscription lock")
            .start();
        subscriber
    }
    async fn watch_session_lifecycle(&self, session: &SessionId, exited: bool) {
        let exited = *self
            .lifecycle_watches
            .lock()
            .expect("lifecycle watch lock")
            .entry(session.clone())
            .or_insert(exited);
        if let Ok(agent) = self.agent() {
            agent.watch_session_lifecycle(session, exited).await;
        }
    }
    fn queued_prompts(&self) -> Option<&dyn QueuedPromptPort> {
        Some(self)
    }
    fn session_control(&self) -> Option<&dyn SessionControlPort> {
        Some(self)
    }
    fn workspace_runtime(&self) -> Option<&dyn WorkspaceRuntimePort> {
        Some(self)
    }
    async fn terminal_input(
        &self,
        session: &SessionId,
        new_session: bool,
        clear: Option<&str>,
    ) -> Result<Option<String>, AgentError> {
        self.agent()?
            .terminal_input(session, new_session, clear)
            .await
    }
    async fn session_client_id(&self, session: &SessionId) -> Option<String> {
        self.agent().ok()?.session_client_id(session).await
    }
    async fn session_capabilities(&self, session: &SessionId) -> crate::SessionCapabilities {
        match self.agent() {
            Ok(agent) => agent.session_capabilities(session).await,
            Err(_) => crate::SessionCapabilities::default(),
        }
    }
    async fn session_access(&self, session: &SessionId) -> crate::SessionAccess {
        match self.agent() {
            Ok(agent) => agent.session_access(session).await,
            Err(_) => crate::SessionAccess::Offline,
        }
    }
    async fn is_subagent(&self, session: &SessionId) -> Result<bool, AgentError> {
        self.agent()?.is_subagent(session).await
    }
    async fn refresh(&self) -> Result<(), AgentError> {
        self.agent()?.refresh().await
    }
    async fn is_read_only(&self, session: &SessionId) -> bool {
        match self.agent() {
            Ok(agent) => agent.is_read_only(session).await,
            Err(_) => true,
        }
    }
    async fn list_sessions(
        &self,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<SessionPage, AgentError> {
        self.agent()?.list_sessions(cursor, limit).await
    }
    async fn session_metadata(
        &self,
        session: &SessionId,
    ) -> Result<Vec<crate::SessionSummary>, AgentError> {
        self.agent()?.session_metadata(session).await
    }
    async fn read_history(
        &self,
        session: &SessionId,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<HistoryPage, AgentError> {
        self.agent()?.read_history(session, cursor, limit).await
    }
    async fn read_turn_input(
        &self,
        session: &SessionId,
        turn_id: &str,
    ) -> Result<Option<String>, AgentError> {
        self.agent()?.read_turn_input(session, turn_id).await
    }
    async fn attach(&self, session: &SessionId) -> Result<(), AgentError> {
        self.agent()?.attach(session).await
    }
    async fn unsubscribe(&self, session: &SessionId) -> Result<(), AgentError> {
        self.agent()?.unsubscribe(session).await
    }
    async fn start_turn(&self, session: &SessionId, text: &str) -> Result<String, AgentError> {
        self.agent()?.start_turn(session, text).await
    }
    async fn steer(
        &self,
        session: &SessionId,
        turn: &str,
        text: &str,
    ) -> Result<String, AgentError> {
        self.agent()?.steer(session, turn, text).await
    }
    async fn interrupt(&self, session: &SessionId, turn: &str) -> Result<(), AgentError> {
        self.agent()?.interrupt(session, turn).await
    }
    async fn resolve_interaction(&self, decision: InteractionDecision) -> Result<(), AgentError> {
        self.agent()?.resolve_interaction(decision).await
    }
}
#[async_trait]
impl QueuedPromptPort for DeferredAgent {
    async fn queue_prompt(
        &self,
        session: &SessionId,
        text: &str,
        id: &str,
    ) -> Result<QueuedPrompt, AgentError> {
        self.agent()?
            .queued_prompts()
            .ok_or_else(unsupported)?
            .queue_prompt(session, text, id)
            .await
    }
    async fn list_queued_prompts(
        &self,
        session: &SessionId,
    ) -> Result<Vec<QueuedPrompt>, AgentError> {
        self.agent()?
            .queued_prompts()
            .ok_or_else(unsupported)?
            .list_queued_prompts(session)
            .await
    }
    async fn queue_status(&self, session: &SessionId) -> Result<Option<String>, AgentError> {
        self.agent()?
            .queued_prompts()
            .ok_or_else(unsupported)?
            .queue_status(session)
            .await
    }
    async fn control_queue(&self, session: &SessionId, action: &str) -> Result<(), AgentError> {
        self.agent()?
            .queued_prompts()
            .ok_or_else(unsupported)?
            .control_queue(session, action)
            .await
    }
}
#[async_trait]
impl SessionControlPort for DeferredAgent {
    async fn run_session_command(
        &self,
        session: &SessionId,
        command: SessionCommand,
    ) -> Result<SessionCommandResult, AgentError> {
        self.agent()?
            .session_control()
            .ok_or_else(unsupported)?
            .run_session_command(session, command)
            .await
    }
}
#[async_trait]
impl WorkspaceRuntimePort for DeferredAgent {
    fn default_directory(&self) -> String {
        self.directory.clone()
    }
    async fn resolve_directory(&self, input: &str, base: &str) -> Result<String, AgentError> {
        self.agent()?
            .workspace_runtime()
            .ok_or_else(unsupported)?
            .resolve_directory(input, base)
            .await
    }
    async fn list_directories(
        &self,
        directory: &str,
        page: usize,
        show_hidden: bool,
    ) -> Result<agentix_domain::WorkspaceDirectoryPage, AgentError> {
        self.agent()?
            .workspace_runtime()
            .ok_or_else(unsupported)?
            .list_directories(directory, page, show_hidden)
            .await
    }
    async fn snapshot(&self) -> Result<Option<MultiplexerSnapshot>, AgentError> {
        self.agent()?
            .workspace_runtime()
            .ok_or_else(unsupported)?
            .snapshot()
            .await
    }
    async fn mutate(
        &self,
        mutation: MultiplexerMutation,
    ) -> Result<MultiplexerMutationResult, AgentError> {
        self.agent()?
            .workspace_runtime()
            .ok_or_else(unsupported)?
            .mutate(mutation)
            .await
    }
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_cancels_in_flight_connection_before_returning() {
        struct Attempt(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Attempt {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let entered = Arc::new(tokio::sync::Notify::new());
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let deferred = DeferredAgent::new("test", String::new(), {
            let entered = entered.clone();
            let dropped = dropped.clone();
            move || {
                let entered = entered.clone();
                let dropped = dropped.clone();
                async move {
                    let _attempt = Attempt(dropped);
                    entered.notify_one();
                    std::future::pending().await
                }
            }
        });
        entered.notified().await;
        deferred.shutdown().await.unwrap();
        assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
        deferred.shutdown().await.unwrap();
    }
}
