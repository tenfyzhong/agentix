mod background;
mod checkout;
mod goal_input;
mod observed;
mod rollout_history;

#[cfg(test)]
mod daemon_tests;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use agentix_domain::{
    AgentAdapter, AgentError, AgentEvent, GoalCommand, HistoryPage, InteractionDecision,
    MultiplexerMutation, MultiplexerMutationResult, MultiplexerSnapshot, QueuedPrompt,
    QueuedPromptPort, SessionCommand, SessionCommandChoice, SessionCommandResult,
    SessionControlPort, SessionId, SessionPage, SessionStatus, SessionSummary, TerminalLocation,
    ToolSummary, TurnStatus, TurnSummary, WorkspaceRuntimePort,
};
use async_trait::async_trait;
use futures_util::future::try_join_all;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use thiserror::Error;
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::sync::{Mutex, Notify, broadcast, oneshot};
use tokio_tungstenite::tungstenite::Message;

use crate::endpoint::CodexEndpoint;
use crate::multiplexer::{WorkspaceManager, session_at_location, started_session};
use crate::process::{CodexProcessDiscovery, RunningSessionResolver, confirm_exited_sessions};
use crate::protocol::{
    ModelDescriptor, ModelListResult, ProtocolError, QueueAddResult, QueueListResult,
    QueuedSubmission, RpcError, ServerMessage, TurnStartResult, TurnSteerResult,
    decode_server_frame, item_summary, parse_session_status, parse_turn_status,
};

type Socket = crate::proxy::Socket;
type Writer = SplitSink<Socket, Message>;
type Reader = SplitStream<Socket>;
type PendingMap = HashMap<i64, oneshot::Sender<Result<Value, RpcError>>>;

struct PendingRequest<'a> {
    pending: &'a StdMutex<PendingMap>,
    id: i64,
}

impl Drop for PendingRequest<'_> {
    fn drop(&mut self) {
        self.pending.lock().unwrap().remove(&self.id);
    }
}

struct ConnectionState {
    generation: AtomicU64,
    changed: Notify,
}

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
const DAEMON_START_TIMEOUT: Duration = Duration::from_secs(10);
const DAEMON_READY_TIMEOUT: Duration = Duration::from_secs(5);
const DAEMON_READY_POLL_INTERVAL: Duration = Duration::from_millis(100);
const RUNNING_SESSION_POLL_INTERVAL: Duration = Duration::from_secs(10);
const ATTACHED_CONTENT_POLL_INTERVAL: Duration = RUNNING_SESSION_POLL_INTERVAL;
const MULTIPLEXER_SESSION_START_TIMEOUT: Duration = Duration::from_secs(10);
const MULTIPLEXER_SESSION_POLL_INTERVAL: Duration = Duration::from_millis(200);
const PENDING_RESUME_TIMEOUT: Duration = Duration::from_secs(3);
const PENDING_RESUME_POLL_INTERVAL: Duration = Duration::from_millis(50);
const IDEMPOTENT_REQUEST_RETRY_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("Codex request outcome is uncertain: {0}")]
    Uncertain(#[source] Box<ClientError>),
    #[error("failed to connect to Codex socket: {0}")]
    Connect(#[from] std::io::Error),
    #[error("failed to run Codex daemon start command {command}: {source}")]
    DaemonStart {
        command: PathBuf,
        source: std::io::Error,
    },
    #[error("{0}")]
    LoginEnvironment(#[source] anyhow::Error),
    #[error("Codex daemon start command timed out: {0}")]
    DaemonStartTimeout(PathBuf),
    #[error("Codex daemon start command {command} exited with {status}: {stderr}")]
    DaemonStartFailed {
        command: PathBuf,
        status: ExitStatus,
        stderr: String,
    },
    #[error("Codex WebSocket error: {0}")]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("Codex protocol error: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("Codex RPC {code}: {message}")]
    Rpc { code: i64, message: String },
    #[error("Codex RPC response channel closed")]
    ResponseClosed,
    #[error("Codex RPC request timed out")]
    Timeout,
    #[error("Codex response has an invalid shape: {0}")]
    InvalidResponse(&'static str),
    #[error("Codex session {0} has no connected Codex client")]
    ClientDisconnected(SessionId),
    #[error("invalid running-session cursor")]
    InvalidCursor,
    #[error("Codex session {0} has no rollout and cannot be attached")]
    NoRollout(SessionId),
    #[error(
        "This session is connected read-only because another Codex process owns it. Use the original Codex session to send messages or change it."
    )]
    ReadOnlySession,
    #[error("Codex process discovery failed: {0}")]
    ProcessDiscovery(String),
    #[error("Codex process discovery task failed: {0}")]
    ProcessDiscoveryTask(#[from] tokio::task::JoinError),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TopicProcessState {
    Unobserved,
    Running,
    Exited,
}

impl TopicProcessState {
    fn mark_running(&mut self) -> bool {
        std::mem::replace(self, Self::Running) == Self::Exited
    }
}

#[derive(Clone)]
pub struct CodexClient {
    writer: Arc<Mutex<Writer>>,
    pending: Arc<StdMutex<PendingMap>>,
    next_id: Arc<AtomicI64>,
    events: broadcast::Sender<AgentEvent>,
    connection: Arc<ConnectionState>,
    subscriptions: Arc<Mutex<HashSet<SessionId>>>,
    observed: Arc<Mutex<HashMap<SessionId, Option<TurnSummary>>>>,
    rollout_history: Arc<Mutex<rollout_history::RolloutHistory>>,
    completed_turns: Arc<Mutex<HashMap<SessionId, String>>>,
    background_turn_notifications: Arc<AtomicBool>,
    process_sessions: Arc<Mutex<HashSet<SessionId>>>,
    exited_process_sessions: Arc<Mutex<HashSet<SessionId>>>,
    topic_processes: Arc<StdMutex<HashMap<SessionId, TopicProcessState>>>,
    pending_resumes: Arc<Mutex<HashSet<SessionId>>>,
    checkout_choices: Arc<Mutex<HashMap<String, checkout::PendingCheckout>>>,
    terminal_interactions_enabled: Arc<AtomicBool>,
    token_usage: Arc<Mutex<HashMap<SessionId, Value>>>,
    process_discovery: Option<CodexProcessDiscovery>,
    registry: Option<crate::ClientRegistry>,
    runtime: Option<Arc<crate::connection::ConnectionManager>>,
    tasks: Option<Arc<crate::connection::ClientTasks>>,
    running_session_resolver: Arc<Mutex<RunningSessionResolver>>,
    workspace: WorkspaceManager,
}

impl CodexClient {
    /// Stop the app-server launched by this runtime, even if client clones remain.
    pub async fn shutdown(&self) -> anyhow::Result<()> {
        if let Some(runtime) = &self.runtime {
            runtime.shutdown().await?;
        }
        Ok(())
    }

    #[must_use]
    pub fn with_optional_multiplexer(
        self,
        driver: Option<Arc<dyn agentix_multiplexer::MultiplexerDriver>>,
    ) -> Self {
        match driver {
            Some(driver) => self.with_multiplexer(driver),
            None => self,
        }
    }
    #[must_use]
    pub fn with_multiplexer(self, driver: Arc<dyn agentix_multiplexer::MultiplexerDriver>) -> Self {
        self.workspace.set_driver(driver);
        self
    }
    pub async fn connect(endpoint: CodexEndpoint) -> Result<Self, ClientError> {
        Self::connect_with_command(endpoint, Path::new("codex")).await
    }

    pub async fn connect_with_command(
        endpoint: CodexEndpoint,
        command: &Path,
    ) -> Result<Self, ClientError> {
        Self::connect_with_command_and_working_directory(endpoint, command, Path::new("~")).await
    }

    pub async fn connect_with_command_and_working_directory(
        endpoint: CodexEndpoint,
        command: &Path,
        working_directory: &Path,
    ) -> Result<Self, ClientError> {
        Self::connect_with_background_turn_notifications(endpoint, command, working_directory, true)
            .await
    }

    pub async fn connect_with_background_turn_notifications(
        endpoint: CodexEndpoint,
        command: &Path,
        working_directory: &Path,
        background_turn_notifications: bool,
    ) -> Result<Self, ClientError> {
        Self::connect_inner(
            endpoint,
            command,
            working_directory,
            Arc::new(AtomicBool::new(background_turn_notifications)),
            None,
        )
        .await
    }

    fn ensure_registered(&self, session: &SessionId) -> Result<(), AgentError> {
        if let Some(registry) = &self.registry
            && !registry.has_session(session.as_str())
        {
            return Err(agent_error(ClientError::ClientDisconnected(
                session.clone(),
            )));
        }
        Ok(())
    }

    pub async fn connect_with_proxy(
        listen: &str,
        upstream: CodexEndpoint,
        command: &Path,
        working_directory: &Path,
        background_turn_notifications: bool,
    ) -> anyhow::Result<Self> {
        Self::connect_with_proxy_options(
            listen,
            upstream,
            command,
            working_directory,
            background_turn_notifications,
            &crate::ProxyOptions::default(),
        )
        .await
    }

    pub async fn connect_with_proxy_options(
        listen: &str,
        upstream: CodexEndpoint,
        command: &Path,
        working_directory: &Path,
        background_turn_notifications: bool,
        options: &crate::ProxyOptions,
    ) -> anyhow::Result<Self> {
        Self::connect_with_proxy_notification_setting(
            listen,
            upstream,
            command,
            working_directory,
            Arc::new(AtomicBool::new(background_turn_notifications)),
            options,
        )
        .await
    }

    /// Use a shared notification switch so deferred connections follow runtime reloads.
    pub async fn connect_with_proxy_notification_setting(
        listen: &str,
        upstream: CodexEndpoint,
        command: &Path,
        working_directory: &Path,
        background_turn_notifications: Arc<AtomicBool>,
        options: &crate::ProxyOptions,
    ) -> anyhow::Result<Self> {
        let runtime =
            crate::connection::ConnectionManager::start(listen, &upstream, command, options)
                .await?;
        let mut client = Self::connect_inner(
            upstream,
            command,
            working_directory,
            background_turn_notifications,
            Some(runtime.proxy.registry()),
        )
        .await?;
        client.workspace.set_argv(crate::multiplexer::launch_argv(
            command,
            runtime.proxy.endpoint(),
        ));
        client.runtime = Some(Arc::new(runtime));
        Ok(client)
    }

    /// Connect directly for RPC and follow the proxy's connection-owned registry.
    /// A missing proxy is normal when no terminal has launched Codex yet.
    pub async fn connect_shared(
        listen: &Path,
        upstream: CodexEndpoint,
        command: &Path,
        working_directory: &Path,
        background_turn_notifications: Arc<AtomicBool>,
        launch_argv: Vec<String>,
    ) -> anyhow::Result<Self> {
        let registry = crate::ClientRegistry::mirror();
        let mut client = Self::connect_inner(
            upstream.clone(),
            command,
            working_directory,
            background_turn_notifications,
            Some(registry.clone()),
        )
        .await?;
        client.workspace.set_argv(launch_argv);
        let existing = crate::proxy_control_path(listen).exists();
        let follower = tokio::spawn(crate::connection::follow_proxy(
            listen.to_owned(),
            upstream,
            registry.clone(),
        ));
        // Register cancellation before the first await so a cancelled startup
        // cannot leave a detached subscriber behind.
        client
            .tasks
            .as_mut()
            .and_then(Arc::get_mut)
            .expect("new Codex client owns its tasks")
            .0
            .push(follower);
        if existing
            && tokio::time::timeout(Duration::from_secs(2), registry.mirror_ready())
                .await
                .is_err()
        {
            tracing::warn!("Codex proxy not ready during startup; retrying in the background");
        }
        Ok(client)
    }

    pub async fn connect_with_registry(
        endpoint: CodexEndpoint,
        command: &Path,
        working_directory: &Path,
        background_turn_notifications: bool,
        registry: crate::ClientRegistry,
    ) -> Result<Self, ClientError> {
        Self::connect_inner(
            endpoint,
            command,
            working_directory,
            Arc::new(AtomicBool::new(background_turn_notifications)),
            Some(registry),
        )
        .await
    }

    async fn connect_inner(
        endpoint: CodexEndpoint,
        command: &Path,
        working_directory: &Path,
        background_turn_notifications: Arc<AtomicBool>,
        registry: Option<crate::ClientRegistry>,
    ) -> Result<Self, ClientError> {
        let process_discovery = if registry.is_some() {
            None
        } else {
            CodexProcessDiscovery::for_endpoint(&endpoint)
        };
        let mut workspace = WorkspaceManager::new(
            crate::multiplexer::launch_argv(
                command,
                &format!("unix://{}", endpoint.socket_path().display()),
            ),
            working_directory,
        );
        // Remote app-server sessions otherwise inherit the server's cwd, not the pane's.
        workspace.set_cwd_argument("--cd");
        let websocket = connect_managed_socket(&endpoint, command).await?;
        let (writer, reader) = websocket.split();
        let writer = Arc::new(Mutex::new(writer));
        let pending = Arc::new(StdMutex::new(HashMap::new()));
        let subscriptions = Arc::new(Mutex::new(HashSet::new()));
        let completed_turns = Arc::new(Mutex::new(HashMap::new()));
        let process_sessions = Arc::new(Mutex::new(HashSet::new()));
        let exited_process_sessions = Arc::new(Mutex::new(HashSet::new()));
        let pending_resumes = Arc::new(Mutex::new(HashSet::new()));
        let token_usage = Arc::new(Mutex::new(HashMap::new()));
        let (events, _) = broadcast::channel(512);
        let connection = Arc::new(ConnectionState {
            generation: AtomicU64::new(NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)),
            changed: Notify::new(),
        });
        let reader_task = tokio::spawn(read_loop(
            reader,
            Arc::clone(&writer),
            Arc::clone(&pending),
            Arc::clone(&subscriptions),
            Arc::clone(&completed_turns),
            Arc::clone(&token_usage),
            events.clone(),
            endpoint,
            Arc::clone(&connection),
        ));

        let mut client = Self {
            writer,
            pending,
            next_id: Arc::new(AtomicI64::new(2)),
            events,
            connection,
            subscriptions,
            observed: Arc::new(Mutex::new(HashMap::new())),
            rollout_history: Arc::new(Mutex::new(rollout_history::RolloutHistory::default())),
            completed_turns,
            background_turn_notifications,
            process_sessions,
            exited_process_sessions,
            topic_processes: Arc::default(),
            pending_resumes,
            checkout_choices: Arc::new(Mutex::new(HashMap::new())),
            terminal_interactions_enabled: Arc::new(AtomicBool::new(false)),
            token_usage,
            process_discovery,
            registry,
            runtime: None,
            tasks: None,
            running_session_resolver: Arc::new(Mutex::new(RunningSessionResolver::default())),
            workspace,
        };
        let _ = client.events.send(AgentEvent::Connected {
            generation: client.connection.generation.load(Ordering::Acquire),
        });
        // The monitor borrows shared state through a clone without task/runtime
        // ownership. Otherwise its own lifetime would retain the final owner.
        let monitor_task = tokio::spawn(monitor_running_sessions(client.clone()));
        let content_task = tokio::spawn(monitor_attached_content(client.clone()));
        let background_task = tokio::spawn(monitor_background_turns(client.clone()));
        client.tasks = Some(Arc::new(crate::connection::ClientTasks(vec![
            reader_task,
            monitor_task,
            content_task,
            background_task,
        ])));
        Ok(client)
    }

    /// Change background polling without replacing the live transport.
    pub fn set_background_turn_notifications(&self, enabled: bool) {
        self.background_turn_notifications
            .store(enabled, Ordering::Relaxed);
        if let Some(registry) = &self.registry {
            registry.wake();
        }
    }

    pub fn client_bindings(&self) -> Vec<crate::ClientBinding> {
        self.registry
            .as_ref()
            .map(crate::ClientRegistry::snapshot)
            .unwrap_or_default()
    }

    pub async fn list_sessions(
        &self,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<SessionPage, ClientError> {
        if let Some(registry) = &self.registry {
            let ids = registry
                .snapshot()
                .into_iter()
                .flat_map(|c| c.sessions)
                .collect::<std::collections::BTreeSet<_>>();
            let ids = ids.into_iter().map(SessionId::new).collect::<Vec<_>>();
            let mut sessions = self.read_sessions(&ids).await?;
            let panes = self.workspace.process_locations().await.unwrap_or_default();
            let terminals = registry.session_terminals(&panes);
            let current = registry
                .snapshot()
                .into_iter()
                .flat_map(|c| c.sessions)
                .collect::<std::collections::HashSet<_>>();
            sessions.retain(|s| current.contains(s.id.as_str()));
            for session in &mut sessions {
                session.terminal = terminals.get(session.id.as_str()).cloned();
            }
            sessions.sort_by(|a, b| {
                b.updated_at
                    .cmp(&a.updated_at)
                    .then_with(|| b.id.as_str().cmp(a.id.as_str()))
            });
            return page_running_sessions(&sessions, cursor.as_deref(), limit);
        }
        let Some(discovery) = self.process_discovery.clone() else {
            return self.list_loaded_sessions(cursor, limit).await;
        };
        // Serialize snapshots as well as matching across foreground and monitor queries.
        let mut resolver = self.running_session_resolver.lock().await;
        let (loaded_ids, _) = self.loaded_session_ids(None, None).await?;
        let loaded = self.read_sessions(&loaded_ids).await?;
        let snapshot = discovery
            .discover(&self.workspace.process_locations().await.unwrap_or_default())
            .map_err(|error| ClientError::ProcessDiscovery(error.to_string()))?;
        let selection = resolver.resolve(&loaded, &snapshot);
        drop(resolver);
        let selected = selection.ids;
        let terminal_locations = selection.terminals;
        let loaded_ids = loaded_ids.into_iter().collect::<HashSet<_>>();
        let missing_ids = selected
            .difference(&loaded_ids)
            .cloned()
            .collect::<Vec<_>>();
        let mut sessions = loaded
            .into_iter()
            .filter(|session| selected.contains(&session.id))
            .collect::<Vec<_>>();
        let direct_sessions = self.read_sessions(&missing_ids).await?;
        sessions.extend(direct_sessions);
        for session in &mut sessions {
            session.terminal = terminal_locations.get(&session.id).cloned();
        }
        sessions.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.id.as_str().cmp(left.id.as_str()))
        });
        page_running_sessions(&sessions, cursor.as_deref(), limit)
    }

    async fn list_loaded_sessions(
        &self,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<SessionPage, ClientError> {
        let (ids, next_cursor) = self.loaded_session_ids(cursor, Some(limit)).await?;
        let sessions = self.read_sessions(&ids).await?;
        Ok(SessionPage {
            sessions,
            next_cursor,
        })
    }

    async fn loaded_session_ids(
        &self,
        cursor: Option<String>,
        limit: Option<u32>,
    ) -> Result<(Vec<SessionId>, Option<String>), ClientError> {
        let result = self
            .request(
                "thread/loaded/list",
                json!({
                    "cursor": cursor,
                    "limit": limit
                }),
            )
            .await?;
        let data = result
            .get("data")
            .and_then(Value::as_array)
            .ok_or(ClientError::InvalidResponse("thread/loaded/list data"))?;
        let ids = data
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(SessionId::new)
                    .ok_or(ClientError::InvalidResponse("loaded thread id"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((
            ids,
            result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_owned),
        ))
    }

    async fn read_sessions(&self, ids: &[SessionId]) -> Result<Vec<SessionSummary>, ClientError> {
        let sessions = try_join_all(ids.iter().map(|id| async move {
            let thread = self.read_thread(id, false).await?;
            if (self.registry.is_none() && !thread_has_rollout(&thread))
                || (self.process_discovery.is_some() && thread_is_subagent(&thread))
            {
                return Ok(None);
            }
            let mut summary = parse_session_summary(&thread)?;
            if summary.status == SessionStatus::NotLoaded {
                match self.latest_stored_turn(id).await {
                    Ok(Some(turn)) => {
                        summary.status = match turn.status {
                            agentix_domain::TurnStatus::InProgress => SessionStatus::Active,
                            agentix_domain::TurnStatus::Completed
                            | agentix_domain::TurnStatus::Interrupted
                            | agentix_domain::TurnStatus::Failed => SessionStatus::Idle,
                            agentix_domain::TurnStatus::Unknown => SessionStatus::Unknown,
                        };
                    }
                    Ok(None) => {}
                    Err(error) => tracing::debug!(%error, session = %id, "failed to read external session status"),
                }
            }
            Ok::<_, ClientError>(Some(summary))
        }))
        .await?;
        Ok(sessions.into_iter().flatten().collect())
    }

    async fn read_thread(
        &self,
        session_id: &SessionId,
        include_turns: bool,
    ) -> Result<Value, ClientError> {
        let thread = self
            .request_after_reconnect(
                "thread/read",
                json!({
                    "threadId": session_id.as_str(),
                    "includeTurns": include_turns
                }),
            )
            .await?
            .get("thread")
            .cloned()
            .ok_or(ClientError::InvalidResponse("thread/read thread"))?;
        self.rollout_history
            .lock()
            .await
            .remember_path(session_id, thread["path"].as_str());
        Ok(thread)
    }

    async fn wait_for_workspace_session(
        &self,
        location: &TerminalLocation,
        known_sessions: &HashSet<SessionId>,
        cwd: &Path,
    ) -> Result<SessionSummary, AgentError> {
        let deadline = tokio::time::Instant::now() + MULTIPLEXER_SESSION_START_TIMEOUT;
        loop {
            let discovery_error = match self.list_sessions(None, u32::MAX).await {
                Ok(page) => {
                    let session = if self.registry.is_some() {
                        session_at_location(&page.sessions, location)
                            .filter(|session| !known_sessions.contains(&session.id))
                    } else {
                        started_session(&page.sessions, location, known_sessions, cwd)
                    };
                    if let Some(session) = session {
                        let mut session = session.clone();
                        session.terminal = Some(location.clone());
                        return Ok(session);
                    }
                    None
                }
                Err(error) => Some(error.to_string()),
            };

            let pane_exists = self
                .workspace
                .pane_exists(location)
                .await
                .map_err(|error| AgentError::Rejected(error.to_string()))?;
            if !pane_exists {
                return Err(AgentError::Rejected(format!(
                    "Codex exited before creating a session in {} pane {}",
                    location.multiplexer, location.pane_id
                )));
            }
            if tokio::time::Instant::now() >= deadline {
                let detail = discovery_error
                    .map(|error| format!("; last discovery error: {error}"))
                    .unwrap_or_default();
                return Err(AgentError::Rejected(format!(
                    "timed out waiting for Codex to create a session in {} pane {}{}",
                    location.multiplexer, location.pane_id, detail
                )));
            }
            tokio::time::sleep(MULTIPLEXER_SESSION_POLL_INTERVAL).await;
        }
    }

    async fn resume_pending_session(&self, session_id: &SessionId) -> Result<(), ClientError> {
        if !self.pending_resumes.lock().await.contains(session_id) {
            return Ok(());
        }
        let deadline = tokio::time::Instant::now() + PENDING_RESUME_TIMEOUT;
        loop {
            if self.try_resume_pending_session(session_id).await? {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(ClientError::NoRollout(session_id.clone()));
            }
            tokio::time::sleep(PENDING_RESUME_POLL_INTERVAL).await;
        }
    }

    async fn try_resume_pending_session(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, ClientError> {
        if !self.pending_resumes.lock().await.contains(session_id) {
            return Ok(true);
        }
        let result = self
            .request_after_reconnect("thread/resume", thread_resume_params(session_id))
            .await;
        if !self.pending_resumes.lock().await.contains(session_id) {
            return Ok(false);
        }
        if self.ensure_registered(session_id).is_err() {
            return Ok(false);
        }
        match result {
            Ok(_) => {
                self.pending_resumes.lock().await.remove(session_id);
                Ok(true)
            }
            Err(error) if is_rollout_initializing(&error) => Ok(false),
            Err(ClientError::Rpc {
                code: -32600,
                message,
            }) if message.contains("already has an active writer") => {
                // The first turn can acquire its writer after provisional attach.
                // Start from an empty cursor so that turn is delivered, not skipped.
                self.observed
                    .lock()
                    .await
                    .entry(session_id.clone())
                    .or_insert(None);
                self.subscriptions.lock().await.remove(session_id);
                self.pending_resumes.lock().await.remove(session_id);
                Ok(true)
            }
            Err(error) => Err(error),
        }
    }

    async fn attach_inner(&self, session_id: &SessionId) -> Result<(), AgentError> {
        if let Err(error) = self.ensure_registered(session_id) {
            // Keep offline saved bindings eligible for recovery when the proxy
            // observes the original client reconnecting.
            self.exited_process_sessions
                .lock()
                .await
                .insert(session_id.clone());
            self.process_sessions
                .lock()
                .await
                .insert(session_id.clone());
            return Err(error);
        }
        if self.observed.lock().await.contains_key(session_id) {
            return Ok(());
        }
        let thread = self
            .read_thread(session_id, false)
            .await
            .map_err(agent_error)?;
        if self.registry.is_none() && !thread_has_rollout(&thread) {
            return Err(agent_error(ClientError::NoRollout(session_id.clone())));
        }
        let resumed = self
            .request_after_reconnect("thread/resume", thread_resume_params(session_id))
            .await;
        self.ensure_registered(session_id)?;
        match resumed {
            Ok(_) => {
                self.pending_resumes.lock().await.remove(session_id);
                self.exited_process_sessions.lock().await.remove(session_id);
            }
            Err(error) if is_rollout_initializing(&error) => {
                let running = self
                    .list_sessions(None, u32::MAX)
                    .await
                    .map_err(agent_error)?
                    .sessions
                    .into_iter()
                    .any(|session| session.id == *session_id);
                if !running {
                    return Err(agent_error(error));
                }
                self.pending_resumes.lock().await.insert(session_id.clone());
            }
            Err(ClientError::Rpc {
                code: -32600,
                message,
            }) if message.contains("already has an active writer") => {
                let latest = self
                    .latest_stored_turn(session_id)
                    .await
                    .map_err(agent_error)?;
                self.observed
                    .lock()
                    .await
                    .insert(session_id.clone(), latest);
                self.exited_process_sessions.lock().await.remove(session_id);
                if self.process_discovery.is_some() || self.registry.is_some() {
                    self.process_sessions
                        .lock()
                        .await
                        .insert(session_id.clone());
                }
                return Ok(());
            }
            Err(error) => return Err(agent_error(error)),
        }
        self.subscriptions.lock().await.insert(session_id.clone());
        if self.process_discovery.is_some() || self.registry.is_some() {
            self.process_sessions
                .lock()
                .await
                .insert(session_id.clone());
        }
        Ok(())
    }

    async fn recover_pending_session(&self, session: &SessionId) -> Result<(), ClientError> {
        if !self.try_resume_pending_session(session).await? {
            return Ok(());
        }
        if self.observed.lock().await.contains_key(session) {
            self.poll_observed_session(session).await;
            return Ok(());
        }
        let turn = match self.latest_stored_turn(session).await {
            Ok(turn) => turn,
            Err(error) => {
                if self.subscriptions.lock().await.contains(session) {
                    self.pending_resumes.lock().await.insert(session.clone());
                }
                return Err(error);
            }
        };
        if self.registry.is_some()
            && turn.is_none()
            && self.subscriptions.lock().await.contains(session)
        {
            // An empty successful resume does not prove that the first native
            // turn has been observed. Keep recovery interest for its notification.
            self.pending_resumes.lock().await.insert(session.clone());
        }
        // Events before successful resume were not subscribed. Recover their
        // input and output from history without replaying a prompt to the agent.
        if self.subscriptions.lock().await.contains(session)
            && let Some(turn) = turn
        {
            self.publish_turn_snapshot(session, None, &turn).await;
        }
        Ok(())
    }

    async fn resume_exited_session(&self, session_id: &SessionId) -> Result<bool, AgentError> {
        if !self
            .exited_process_sessions
            .lock()
            .await
            .contains(session_id)
        {
            return Ok(false);
        }
        let observed = self.observed.lock().await.contains_key(session_id);
        if self.registry.is_some() && !observed {
            // A binding restored before its client registered has no known access
            // mode yet. Attach normally so an existing writer becomes read-only.
            self.attach(session_id).await?;
            self.exited_process_sessions.lock().await.remove(session_id);
            self.publish_attachment_recovery(session_id);
            return Ok(true);
        }
        let provisional = if observed {
            false
        } else {
            match self
                .request_after_reconnect("thread/resume", thread_resume_params(session_id))
                .await
            {
                Ok(_) => false,
                Err(error) if is_rollout_initializing(&error) => true,
                Err(error) => return Err(agent_error(error)),
            }
        };
        if !self.exited_process_sessions.lock().await.remove(session_id) {
            return Ok(false);
        }
        if !observed {
            self.subscriptions.lock().await.insert(session_id.clone());
        }
        if provisional {
            self.pending_resumes.lock().await.insert(session_id.clone());
        } else {
            self.pending_resumes.lock().await.remove(session_id);
        }
        self.publish_attachment_recovery(session_id);
        Ok(true)
    }

    fn publish_attachment_recovery(&self, session: &SessionId) {
        let mut topics = self.topic_processes.lock().unwrap();
        let resumed = topics
            .get_mut(session)
            .is_none_or(TopicProcessState::mark_running);
        let session_id = session.to_string();
        let event = if resumed {
            AgentEvent::SessionResumed { session_id }
        } else {
            AgentEvent::SessionAvailable { session_id }
        };
        let _ = self.events.send(event);
    }

    fn observe_running_topic_processes(&self, running: &HashSet<SessionId>) {
        let mut topics = self.topic_processes.lock().unwrap();
        for session in running {
            if topics
                .get_mut(session)
                .is_some_and(TopicProcessState::mark_running)
            {
                let _ = self.events.send(AgentEvent::SessionResumed {
                    session_id: session.to_string(),
                });
            }
        }
    }

    async fn publish_detected_exit(&self, session: &SessionId, attached: bool) {
        if attached {
            self.subscriptions.lock().await.remove(session);
            self.pending_resumes.lock().await.remove(session);
            self.exited_process_sessions
                .lock()
                .await
                .insert(session.clone());
        }
        let mut topics = self.topic_processes.lock().unwrap();
        if let Some(state) = topics.get_mut(session) {
            *state = TopicProcessState::Exited;
        }
        let _ = self.events.send(AgentEvent::SessionExited {
            session_id: session.to_string(),
        });
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, ClientError> {
        if method == "agentix/clients" {
            return Ok(json!({"clients":self.client_bindings()}));
        }
        if let Some(id) = params["threadId"].as_str()
            && self.observed.lock().await.contains_key(&SessionId::new(id))
            && !matches!(
                method,
                "thread/read" | "thread/turns/list" | "thread/items/list"
            )
        {
            return Err(ClientError::ReadOnlySession);
        }
        self.request_rpc(method, params).await
    }

    async fn request_rpc(&self, method: &str, params: Value) -> Result<Value, ClientError> {
        agentix_metrics::global()
            .track(agentix_metrics::Operation::CodexRpc, async {
                let id = self.next_id.fetch_add(1, Ordering::Relaxed);
                let (sender, receiver) = oneshot::channel();
                self.pending.lock().unwrap().insert(id, sender);
                let _pending = PendingRequest {
                    pending: &self.pending,
                    id,
                };
                let mut writing = false;
                let response = tokio::time::timeout(Duration::from_secs(30), async {
                    let mut writer = self.writer.lock().await;
                    // A cancelled WebSocket send may already have buffered or transmitted
                    // the frame. Once sending begins, a mutation cannot safely be replayed.
                    writing = true;
                    writer
                        .send(Message::Text(
                            json!({"id": id, "method": method, "params": params})
                                .to_string()
                                .into(),
                        ))
                        .await
                        .map_err(ClientError::WebSocket)?;
                    drop(writer);
                    receiver.await.map_err(|_| ClientError::ResponseClosed)
                })
                .await
                .map_err(|_| request_timeout(method))
                .and_then(std::convert::identity)
                .map_err(|error| {
                    if writing {
                        request_transport_error(method, error)
                    } else {
                        error
                    }
                })?;
                response.map_err(|error| ClientError::Rpc {
                    code: error.code,
                    message: error.message,
                })
            })
            .await
    }

    async fn request_after_reconnect(
        &self,
        method: &str,
        params: Value,
    ) -> Result<Value, ClientError> {
        let deadline = tokio::time::Instant::now() + IDEMPOTENT_REQUEST_RETRY_TIMEOUT;
        loop {
            let generation = self.connection.generation.load(Ordering::Acquire);
            let result = tokio::time::timeout_at(deadline, self.request(method, params.clone()))
                .await
                .map_err(|_| request_timeout(method))?;
            match result {
                Err(ClientError::ResponseClosed | ClientError::WebSocket(_)) => {
                    self.wait_for_reconnect(generation, deadline).await?;
                }
                result => return result,
            }
        }
    }

    async fn wait_for_reconnect(
        &self,
        generation: u64,
        deadline: tokio::time::Instant,
    ) -> Result<(), ClientError> {
        tokio::time::timeout_at(deadline, async {
            loop {
                let notified = self.connection.changed.notified();
                if self.connection.generation.load(Ordering::Acquire) != generation {
                    return;
                }
                notified.await;
            }
        })
        .await
        .map_err(|_| request_timeout("reconnect"))
    }

    pub async fn respond(&self, id: Value, result: Value) -> Result<(), ClientError> {
        if id.get("agentixCheckout").is_some() {
            return self.respond_checkout_choice(&id, &result).await;
        }
        if self
            .registry
            .as_ref()
            .is_some_and(|registry| registry.question_was_resolved(&id))
        {
            return Err(ClientError::Rpc {
                code: -32600,
                message: "This question has already been resolved.".into(),
            });
        }
        if let Some(question) = id.get("agentixAsyncQuestion") {
            let invalid = || ClientError::Rpc {
                code: -32602,
                message: "Invalid asynchronous question answer.".into(),
            };
            let thread = question["threadId"].as_str().ok_or_else(invalid)?;
            let questions = question["questions"].as_array().ok_or_else(invalid)?;
            let mut answers = Vec::new();
            for (index, question) in questions.iter().enumerate() {
                let title = question["title"].as_str().ok_or_else(invalid)?;
                let values = result["answers"][index.to_string()]["answers"]
                    .as_array()
                    .ok_or_else(invalid)?;
                let answer = values
                    .iter()
                    .map(|value| value.as_str().ok_or_else(invalid))
                    .collect::<Result<Vec<_>, _>>()?;
                if answer.is_empty() {
                    return Err(invalid());
                }
                answers.push(format!("{title}\n{}", answer.join("\n")));
            }
            // Like the CLI question editor, send a normal follow-up input.
            // turn/start also accepts input while a turn is running.
            self.request_rpc(
                "turn/start",
                json!({"threadId":thread,"input":[{"type":"text","text":answers.join("\n\n")}]}),
            )
            .await?;
        } else {
            self.writer
                .lock()
                .await
                .send(Message::Text(
                    json!({"id": id, "result": result}).to_string().into(),
                ))
                .await?;
        }
        if let Some(registry) = &self.registry {
            registry.complete_question_on_source(&id).await;
        }
        Ok(())
    }

    async fn paged_history(
        &self,
        session_id: &SessionId,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<HistoryPage, ClientError> {
        let result = self
            .request_after_reconnect(
                "thread/turns/list",
                json!({
                    "threadId": session_id.as_str(),
                    "cursor": cursor,
                    "limit": limit,
                    "sortDirection": "desc",
                    // Recover local display events separately without tool/media payloads.
                    // A single full turn can contain hundreds of MB of media.
                    "itemsView": "summary"
                }),
            )
            .await?;
        let mut page = history_from_result(&result)?;
        self.restore_rollout_history(session_id, &mut page).await;
        self.restore_goal_inputs(session_id, &mut page, None).await;
        Ok(page)
    }

    async fn stable_history(
        &self,
        session_id: &SessionId,
        limit: u32,
    ) -> Result<HistoryPage, ClientError> {
        let result = self
            .request_after_reconnect(
                "thread/read",
                json!({"threadId": session_id.as_str(), "includeTurns": true}),
            )
            .await?;
        let turns = result
            .get("thread")
            .and_then(|thread| thread.get("turns"))
            .and_then(Value::as_array)
            .ok_or(ClientError::InvalidResponse("thread/read turns"))?;
        let start = turns.len().saturating_sub(limit as usize);
        let parsed = turns[start..]
            .iter()
            .map(parse_turn_summary)
            .collect::<Result<Vec<_>, _>>()?;
        let mut page = HistoryPage {
            turns: parsed,
            older_cursor: (start > 0).then(|| format!("fallback:{start}")),
            newer_cursor: None,
        };
        self.restore_goal_inputs(session_id, &mut page, result["thread"]["path"].as_str())
            .await;
        Ok(page)
    }

    async fn available_models(&self) -> Result<Vec<ModelDescriptor>, ClientError> {
        let mut models = Vec::new();
        let mut cursor = None;
        loop {
            let result = self
                .request(
                    "model/list",
                    json!({
                        "cursor": cursor,
                        "limit": 100,
                        "includeHidden": false
                    }),
                )
                .await?;
            let page: ModelListResult = decode_result(result, "model/list result")?;
            models.extend(page.data);
            let next_cursor = page.next_cursor;
            if next_cursor.is_none() {
                break;
            }
            if next_cursor == cursor {
                return Err(ClientError::InvalidResponse("model/list repeated cursor"));
            }
            cursor = next_cursor;
        }
        Ok(models)
    }

    async fn fork_thread(
        &self,
        source_session: &SessionId,
    ) -> Result<SessionCommandResult, ClientError> {
        let result = self
            .request(
                "thread/fork",
                json!({
                    "threadId": source_session.as_str(),
                    "excludeTurns": true
                }),
            )
            .await?;
        self.replacement_result(result, "Forked session", "Forked and attached the session.")
            .await
    }

    async fn replacement_result(
        &self,
        result: Value,
        title: &str,
        body: &str,
    ) -> Result<SessionCommandResult, ClientError> {
        let thread = result
            .get("thread")
            .ok_or(ClientError::InvalidResponse("thread command response"))?;
        let session = parse_session_summary(thread)?;
        self.subscriptions.lock().await.insert(session.id.clone());
        Ok(Self::replacement_session_result(session, title, body))
    }

    fn replacement_session_result(
        session: SessionSummary,
        title: &str,
        body: &str,
    ) -> SessionCommandResult {
        SessionCommandResult {
            title: format!("Codex · {title}"),
            body: body.into(),
            replacement_session: Some(session),
            active_turn: None,
            choices: Vec::new(),
        }
    }

    async fn model_command(
        &self,
        session_id: &SessionId,
        requested: Option<String>,
    ) -> Result<SessionCommandResult, ClientError> {
        let models = self.available_models().await?;
        if let Some(requested) = requested {
            let selected = models.iter().find(|model| {
                model.id.as_deref() == Some(requested.as_str())
                    || model.model.as_deref() == Some(requested.as_str())
            });
            let selected = selected.ok_or_else(|| ClientError::Rpc {
                code: -32602,
                message: format!("unknown model: {requested}"),
            })?;
            let model = selected
                .identifier()
                .ok_or(ClientError::InvalidResponse("model identifier"))?;
            self.request(
                "thread/settings/update",
                json!({"threadId": session_id.as_str(), "model": model}),
            )
            .await?;
            return Ok(SessionCommandResult::message(
                "Codex · Model",
                format!("Model changed to `{model}` for subsequent turns."),
            ));
        }

        let thread = self.read_thread(session_id, false).await?;
        let current = thread
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("default");
        let available = models
            .iter()
            .filter_map(|model| model.id.as_deref().or(model.model.as_deref()))
            .map(|model| format!("- `{model}`"))
            .collect::<Vec<_>>()
            .join("\n");
        let choices = models
            .iter()
            .filter_map(|model| {
                let id = model.id.as_deref().or(model.model.as_deref())?;
                let label = model.display_name.as_deref().unwrap_or(id);
                Some(SessionCommandChoice::new(
                    label,
                    SessionCommand::Model(Some(id.to_owned())),
                ))
            })
            .collect();
        Ok(SessionCommandResult {
            title: "Codex · Model".into(),
            body: format!("**Current:** `{current}`\n\n**Available models**\n\n{available}"),
            replacement_session: None,
            active_turn: None,
            choices,
        })
    }

    async fn reasoning_command(
        &self,
        session_id: &SessionId,
        requested: Option<String>,
    ) -> Result<SessionCommandResult, ClientError> {
        let thread = self.read_thread(session_id, false).await?;
        let models = self.available_models().await?;
        let current_model = thread.get("model").and_then(Value::as_str);
        let supported = models
            .iter()
            .find(|model| {
                model.id.as_deref() == current_model || model.model.as_deref() == current_model
            })
            .into_iter()
            .flat_map(|model| &model.supported_reasoning_efforts)
            .map(|effort| effort.reasoning_effort.as_str())
            .collect::<Vec<_>>();

        if let Some(requested) = requested {
            if !supported.is_empty() && !supported.contains(&requested.as_str()) {
                return Err(ClientError::Rpc {
                    code: -32602,
                    message: format!("unsupported reasoning effort: {requested}"),
                });
            }
            self.request(
                "thread/settings/update",
                json!({"threadId": session_id.as_str(), "effort": requested}),
            )
            .await?;
            return Ok(SessionCommandResult::message(
                "Codex · Reasoning",
                format!("Reasoning effort changed to `{requested}` for subsequent turns."),
            ));
        }

        let current = thread
            .get("reasoningEffort")
            .and_then(Value::as_str)
            .unwrap_or("default");
        let available = if supported.is_empty() {
            "Not advertised by the current model.".into()
        } else {
            supported
                .iter()
                .map(|effort| format!("`{effort}`"))
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let choices = supported
            .iter()
            .map(|effort| {
                SessionCommandChoice::new(
                    title_case(effort),
                    SessionCommand::Reasoning(Some((*effort).to_owned())),
                )
            })
            .collect();
        Ok(SessionCommandResult {
            title: "Codex · Reasoning".into(),
            body: format!("**Current:** `{current}`\n\n**Available:** {available}"),
            replacement_session: None,
            active_turn: None,
            choices,
        })
    }

    async fn plan_command(
        &self,
        session_id: &SessionId,
        enabled: bool,
    ) -> Result<SessionCommandResult, ClientError> {
        let thread = self.read_thread(session_id, false).await?;
        let model = thread
            .get("model")
            .and_then(Value::as_str)
            .ok_or(ClientError::InvalidResponse("thread model"))?;
        let effort = thread
            .get("reasoningEffort")
            .cloned()
            .unwrap_or(Value::Null);
        let mode = if enabled { "plan" } else { "default" };
        self.request(
            "thread/settings/update",
            json!({
                "threadId": session_id.as_str(),
                "collaborationMode": {
                    "mode": mode,
                    "settings": {
                        "model": model,
                        "reasoning_effort": effort,
                        "developer_instructions": null
                    }
                }
            }),
        )
        .await?;
        Ok(SessionCommandResult::message(
            "Codex · Plan",
            if enabled {
                "Plan mode enabled for subsequent turns. Use `/plan off` to return to default mode."
            } else {
                "Plan mode disabled for subsequent turns."
            },
        ))
    }

    async fn fast_command(
        &self,
        session_id: &SessionId,
        requested: Option<bool>,
    ) -> Result<SessionCommandResult, ClientError> {
        let context = self
            .request("thread/resume", thread_resume_params(session_id))
            .await?;
        let current_model = context
            .get("model")
            .and_then(Value::as_str)
            .ok_or(ClientError::InvalidResponse("thread model"))?;
        let models = self.available_models().await?;
        let model = models
            .iter()
            .find(|model| model.identifier() == Some(current_model))
            .ok_or(ClientError::InvalidResponse("current model descriptor"))?;
        let fast = model
            .service_tiers
            .iter()
            .find(|tier| tier.id == "fast")
            .ok_or_else(|| ClientError::Rpc {
                code: -32602,
                message: format!("model {current_model} does not support Fast mode"),
            })?;
        let enabled = requested.unwrap_or_else(|| {
            context.get("serviceTier").and_then(Value::as_str) != Some(fast.id.as_str())
        });
        self.request(
            "thread/settings/update",
            json!({
                "threadId": session_id.as_str(),
                "serviceTier": if enabled { Value::String(fast.id.clone()) } else { Value::Null }
            }),
        )
        .await?;
        Ok(SessionCommandResult::message(
            "Codex · Fast",
            if enabled {
                format!("Fast mode enabled using `{}`.", fast.name)
            } else {
                "Fast mode disabled; the model's default service tier is active.".into()
            },
        ))
    }

    async fn clear_command(
        &self,
        session_id: &SessionId,
        name: Option<String>,
    ) -> Result<SessionCommandResult, ClientError> {
        let context = self
            .request("thread/resume", thread_resume_params(session_id))
            .await?;
        let result = self
            .request(
                "thread/start",
                json!({
                    "cwd": context.get("cwd").cloned().unwrap_or(Value::Null),
                    "model": context.get("model").cloned().unwrap_or(Value::Null),
                    "approvalPolicy": context.get("approvalPolicy").cloned().unwrap_or(Value::Null),
                    "sandbox": context.get("sandbox").cloned().unwrap_or(Value::Null),
                    "serviceTier": context.get("serviceTier").cloned().unwrap_or(Value::Null)
                }),
            )
            .await?;
        let thread = result
            .get("thread")
            .ok_or(ClientError::InvalidResponse("thread/start thread"))?;
        let new_id = thread
            .get("id")
            .and_then(Value::as_str)
            .ok_or(ClientError::InvalidResponse("thread/start thread id"))?;
        if let Some(name) = &name {
            self.request("thread/name/set", json!({"threadId": new_id, "name": name}))
                .await?;
        }
        if let Some(effort) = context.get("reasoningEffort").and_then(Value::as_str) {
            self.request(
                "thread/settings/update",
                json!({"threadId": new_id, "effort": effort}),
            )
            .await?;
        }
        let mut session = parse_session_summary(thread)?;
        session.name = name.or(session.name);
        self.subscriptions.lock().await.insert(session.id.clone());
        self.pending_resumes.lock().await.insert(session.id.clone());
        Ok(Self::replacement_session_result(
            session,
            "Clear",
            "Started and attached a fresh session.",
        ))
    }

    async fn rename_command(
        &self,
        session_id: &SessionId,
        name: Option<String>,
    ) -> Result<SessionCommandResult, ClientError> {
        let name = name.ok_or_else(|| ClientError::Rpc {
            code: -32602,
            message: "usage: /rename <name>".into(),
        })?;
        self.request(
            "thread/name/set",
            json!({"threadId": session_id.as_str(), "name": name}),
        )
        .await?;
        Ok(SessionCommandResult::message(
            "Codex · Rename",
            format!("Session renamed to **{name}**."),
        ))
    }

    async fn diff_command(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionCommandResult, ClientError> {
        let thread = self.read_thread(session_id, false).await?;
        let cwd = thread
            .get("cwd")
            .and_then(Value::as_str)
            .ok_or(ClientError::InvalidResponse("thread cwd"))?;
        let inside = Command::new("git")
            .args(["rev-parse", "--is-inside-work-tree"])
            .current_dir(cwd)
            .output()
            .await;
        let Ok(inside) = inside else {
            return Ok(SessionCommandResult::message(
                "Codex · Diff",
                format!("`{}` is not a Git worktree.", abbreviate_home(cwd)),
            ));
        };
        if !inside.status.success() {
            return Ok(SessionCommandResult::message(
                "Codex · Diff",
                format!("`{}` is not a Git worktree.", abbreviate_home(cwd)),
            ));
        }
        let mut diff = String::new();
        for arguments in [
            ["diff", "--cached", "--no-ext-diff", "--color=never"],
            ["diff", "--no-ext-diff", "--color=never", ""],
        ] {
            let arguments = arguments
                .iter()
                .filter(|argument| !argument.is_empty())
                .copied()
                .collect::<Vec<_>>();
            let output = Command::new("git")
                .args(arguments)
                .current_dir(cwd)
                .output()
                .await?;
            diff.push_str(&String::from_utf8_lossy(&output.stdout));
        }
        let untracked = Command::new("git")
            .args(["ls-files", "--others", "--exclude-standard", "-z"])
            .current_dir(cwd)
            .output()
            .await?;
        let null_device = if cfg!(windows) { "NUL" } else { "/dev/null" };
        for path in String::from_utf8_lossy(&untracked.stdout)
            .split('\0')
            .filter(|path| !path.is_empty())
        {
            let output = Command::new("git")
                .args([
                    "diff",
                    "--no-index",
                    "--no-ext-diff",
                    "--color=never",
                    "--",
                    null_device,
                    path,
                ])
                .current_dir(cwd)
                .output()
                .await?;
            diff.push_str(&String::from_utf8_lossy(&output.stdout));
        }
        Ok(SessionCommandResult::message(
            "Codex · Diff",
            if diff.is_empty() {
                "No staged, unstaged, or untracked changes.".into()
            } else {
                format!("```diff\n{}\n```", diff.trim_end())
            },
        ))
    }

    async fn goal_command(
        &self,
        session_id: &SessionId,
        command: GoalCommand,
    ) -> Result<SessionCommandResult, ClientError> {
        match command {
            GoalCommand::Show => {
                let result = self
                    .request("thread/goal/get", json!({"threadId": session_id.as_str()}))
                    .await?;
                Ok(SessionCommandResult::message(
                    "Codex · Goal",
                    render_goal(result.get("goal")),
                ))
            }
            GoalCommand::Set(objective) => {
                let result = self
                    .request(
                        "thread/goal/set",
                        json!({
                            "threadId": session_id.as_str(),
                            "objective": objective,
                            "status": "active"
                        }),
                    )
                    .await?;
                Ok(SessionCommandResult::message(
                    "Codex · Goal",
                    render_goal(result.get("goal")),
                ))
            }
            GoalCommand::Pause | GoalCommand::Resume => {
                let status = if matches!(command, GoalCommand::Pause) {
                    "paused"
                } else {
                    "active"
                };
                let result = self
                    .request(
                        "thread/goal/set",
                        json!({"threadId": session_id.as_str(), "status": status}),
                    )
                    .await?;
                Ok(SessionCommandResult::message(
                    "Codex · Goal",
                    render_goal(result.get("goal")),
                ))
            }
            GoalCommand::Clear => {
                self.request(
                    "thread/goal/clear",
                    json!({"threadId": session_id.as_str()}),
                )
                .await?;
                Ok(SessionCommandResult::message(
                    "Codex · Goal",
                    "The thread goal was cleared.",
                ))
            }
        }
    }

    async fn skills_command(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionCommandResult, ClientError> {
        let thread = self.read_thread(session_id, false).await?;
        let cwd = thread
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let result = self
            .request("skills/list", json!({"cwds": [cwd], "forceReload": false}))
            .await?;
        let skills = result
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .flat_map(|entry| {
                entry
                    .get("skills")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
            })
            .filter(|skill| skill.get("enabled").and_then(Value::as_bool) != Some(false))
            .filter_map(|skill| {
                let name = skill.get("name")?.as_str()?;
                let scope = skill
                    .get("scope")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                Some(format!("- **{name}** · `{scope}`"))
            })
            .collect::<Vec<_>>();
        Ok(SessionCommandResult::message(
            "Codex · Skills",
            if skills.is_empty() {
                "No enabled skills are available for this workspace.".into()
            } else {
                skills.join("\n")
            },
        ))
    }

    async fn review_command(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionCommandResult, ClientError> {
        let result: TurnStartResult = decode_result(
            self.request(
                "review/start",
                json!({
                    "threadId": session_id.as_str(),
                    "target": {"type": "uncommittedChanges"}
                }),
            )
            .await?,
            "review/start result",
        )?;
        Ok(SessionCommandResult {
            title: "Codex · Review".into(),
            body: "Reviewing staged, unstaged, and untracked changes.".into(),
            replacement_session: None,
            active_turn: Some(result.turn.id),
            choices: Vec::new(),
        })
    }

    async fn quota_status(&self) -> String {
        match tokio::time::timeout(
            std::time::Duration::from_secs(3),
            self.request("account/rateLimits/read", json!({})),
        )
        .await
        {
            Ok(Ok(value)) => crate::quota::render(&value),
            _ => "Quota unavailable; retry /status later.".into(),
        }
    }

    async fn status_command(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionCommandResult, ClientError> {
        let context = self
            .request("thread/resume", thread_resume_params(session_id))
            .await?;
        let thread = context
            .get("thread")
            .ok_or(ClientError::InvalidResponse("thread/resume thread"))?;
        let goal = self
            .request("thread/goal/get", json!({"threadId": session_id.as_str()}))
            .await?;
        let name = thread
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Untitled");
        let cwd = thread
            .get("cwd")
            .and_then(Value::as_str)
            .map_or_else(|| "unknown".into(), abbreviate_home);
        let model = thread
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("default");
        let effort = thread
            .get("reasoningEffort")
            .and_then(Value::as_str)
            .unwrap_or("default");
        let status = thread
            .get("status")
            .and_then(|status| status.get("type").or(Some(status)))
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let approval = context
            .get("approvalPolicy")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let sandbox = context
            .get("sandbox")
            .and_then(|sandbox| sandbox.get("type"))
            .and_then(Value::as_str)
            .map_or_else(|| "unknown".into(), kebab_case);
        let service_tier = context
            .get("serviceTier")
            .and_then(Value::as_str)
            .unwrap_or("default");
        let writable_roots = context
            .get("runtimeWorkspaceRoots")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(abbreviate_home)
            .map(|root| format!("`{root}`"))
            .collect::<Vec<_>>();
        let usage = self.token_usage.lock().await.get(session_id).cloned();
        let (context_usage, total_usage) = usage.as_ref().map_or_else(
            || ("not reported yet".into(), "not reported yet".into()),
            |usage| {
                let total = usage
                    .get("total")
                    .and_then(|total| total.get("totalTokens"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let last = usage
                    .get("last")
                    .and_then(|last| last.get("totalTokens"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let window = usage
                    .get("modelContextWindow")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let context =
                    if let Some(percent_tenths) = last.saturating_mul(1_000).checked_div(window) {
                        format!(
                            "{last} / {window} tokens ({}.{:01}%)",
                            percent_tenths / 10,
                            percent_tenths % 10
                        )
                    } else {
                        format!("{last} tokens")
                    };
                (context, format!("{total} total"))
            },
        );
        let quota = self.quota_status().await;
        Ok(SessionCommandResult::message(
            "Codex · Status",
            format!(
                "**Session:** {name}\n**ID:** `{}`\n**State:** `{status}`\n**Directory:** `{cwd}`\n**Model:** `{model}`\n**Reasoning:** `{effort}`\n**Service tier:** `{service_tier}`\n**Approval:** `{approval}`\n**Sandbox:** `{sandbox}`\n**Writable roots:** {}\n**Context:** {context_usage}\n**Tokens:** {total_usage}\n\n**Quota**\n\n{quota}\n\n**Goal**\n\n{}",
                session_id.as_str(),
                if writable_roots.is_empty() {
                    "none".into()
                } else {
                    writable_roots.join(", ")
                },
                render_goal(goal.get("goal"))
            ),
        ))
    }

    async fn mcp_command(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionCommandResult, ClientError> {
        let result = self
            .request(
                "mcpServerStatus/list",
                json!({
                    "threadId": session_id.as_str(),
                    "detail": "toolsAndAuthOnly",
                    "limit": 100
                }),
            )
            .await?;
        let servers = result
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|server| {
                let name = server.get("name")?.as_str()?;
                let runtime = server
                    .get("runtimeStatus")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let auth = server
                    .get("authStatus")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let tools = server
                    .get("tools")
                    .and_then(Value::as_object)
                    .map_or(0, serde_json::Map::len);
                Some(format!(
                    "- **{name}** · `{runtime}` · auth `{auth}` · {tools} tools"
                ))
            })
            .collect::<Vec<_>>();
        Ok(SessionCommandResult::message(
            "Codex · MCP",
            if servers.is_empty() {
                "No MCP servers are configured for this session.".into()
            } else {
                servers.join("\n")
            },
        ))
    }
}

impl CodexClient {
    async fn latest_turn_state(
        &self,
        session: &SessionId,
    ) -> Result<Option<(String, TurnStatus)>, ClientError> {
        let (result, field, newest_first) = match self
            .request_after_reconnect(
                "thread/turns/list",
                json!({
                    "threadId": session.as_str(),
                    "limit": 1,
                    "sortDirection": "desc",
                    "itemsView": "notLoaded"
                }),
            )
            .await
        {
            Ok(page) => (page, "data", true),
            Err(ClientError::Rpc { code: -32601, .. }) => {
                (self.read_thread(session, true).await?, "turns", false)
            }
            Err(error) => return Err(error),
        };
        let turns = result[field]
            .as_array()
            .ok_or(ClientError::InvalidResponse("session switch turns"))?;
        let turn = if newest_first {
            turns.first()
        } else {
            turns.last()
        };
        turn.map(|turn| {
            let id = turn["id"]
                .as_str()
                .ok_or(ClientError::InvalidResponse("session switch turn id"))?;
            Ok((id.to_owned(), parse_turn_status(turn["status"].as_str())))
        })
        .transpose()
    }

    async fn latest_turn_for_session_switch(
        &self,
        session: &SessionId,
    ) -> Result<Option<(String, TurnStatus)>, ClientError> {
        match self.latest_turn_state(session).await {
            Err(error)
                if is_thread_unmaterialized(&error)
                    || matches!(&error, ClientError::Rpc { code: -32601, .. }) =>
            {
                // A fresh thread may have no readable history until its first
                // message. Only live idle metadata can authorize the switch.
                let thread = self.read_thread(session, false).await?;
                if parse_session_status(thread.get("status")) == SessionStatus::Idle {
                    Ok(None)
                } else {
                    Err(error)
                }
            }
            result => result,
        }
    }

    fn native_terminal_owner(
        &self,
        session: &SessionId,
    ) -> Result<agentix_domain::TerminalInteractionTarget, AgentError> {
        let owner = self
            .registry
            .as_ref()
            .and_then(|registry| registry.unique_owner(session.as_str()))
            .ok_or_else(|| {
                AgentError::Rejected("A unique original Codex client is required".into())
            })?;
        let pid = owner.verified_pid().ok_or_else(|| {
            AgentError::Rejected("The original Codex process could not be verified".into())
        })?;
        Ok(agentix_domain::TerminalInteractionTarget {
            pid,
            client_id: owner.client_id,
        })
    }

    async fn request_native_exit(
        &self,
        session: &SessionId,
    ) -> Result<SessionCommandResult, AgentError> {
        let owner = self.native_terminal_owner(session)?;
        self.workspace
            .exit_codex_session(owner.pid)
            .await
            .map_err(|error| AgentError::Rejected(error.to_string()))?;
        Ok(SessionCommandResult::message(
            "Codex · Exit",
            "Exit requested in the original Codex CLI.",
        ))
    }

    async fn request_native_new(
        &self,
        session: &SessionId,
    ) -> Result<SessionCommandResult, AgentError> {
        let owner = self.native_terminal_owner(session)?;
        if !self
            .workspace
            .process_locations()
            .await
            .map_err(|e| AgentError::Rejected(e.to_string()))?
            .contains_key(&owner.pid)
        {
            return Err(AgentError::Rejected(
                "Start Codex inside the configured Rex, rmux, or tmux to use /new from IM".into(),
            ));
        }
        let client = self.clone();
        let session = session.clone();
        tokio::spawn(async move {
            let client_id = owner.client_id.clone();
            let result: Result<(), AgentError> = async {
                // Switching only needs turn identity and status, never content
                // enrichment or local rollout reads.
                let turn = client
                    .latest_turn_for_session_switch(&session)
                    .await
                    .map_err(agent_error)?;
                if let Some((id, TurnStatus::InProgress)) = turn {
                    if client.native_terminal_owner(&session)? != owner {
                        return Err(AgentError::Rejected("The original client changed".into()));
                    }
                    client.interrupt(&session, &id).await?;
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
                    loop {
                        let turn = client
                            .latest_turn_for_session_switch(&session)
                            .await
                            .map_err(agent_error)?;
                        if !turn.is_some_and(|(_, status)| status == TurnStatus::InProgress) {
                            break;
                        }
                        if tokio::time::Instant::now() >= deadline {
                            return Err(AgentError::Rejected(
                                "The active task did not stop".into(),
                            ));
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
                if client.native_terminal_owner(&session)? != owner {
                    return Err(AgentError::Rejected("The original client changed".into()));
                }
                client
                    .set_native_session_switch(&session, &client_id, true)
                    .await?;
                let outcome = client
                    .workspace
                    .new_codex_session(owner.pid)
                    .await
                    .map_err(|e| AgentError::Rejected(e.to_string()))?;
                if outcome == agentix_multiplexer::CodexNewSessionOutcome::CheckoutChoice
                    && !client.terminal_interactions_enabled.load(Ordering::Acquire)
                {
                    client
                        .request_checkout_choice(&session, &client_id, owner.pid)
                        .await;
                }
                Ok(())
            }
            .await;
            if let Err(error) = result {
                let _ = client
                    .set_native_session_switch(&session, &client_id, false)
                    .await;
                let _ = client.events.send(AgentEvent::SessionSwitchFailed {
                    session_id: session.to_string(),
                    client_id,
                    reason: error.to_string(),
                });
            }
        });
        Ok(SessionCommandResult::message(
            "New session",
            "Session switch requested",
        ))
    }
}

fn forward_registry_events(
    client: &CodexClient,
    registry: &crate::ClientRegistry,
    lifecycle_sequence: &mut u64,
) {
    if client.events.receiver_count() == 0 {
        return;
    }
    for (sequence, event) in registry.lifecycle_since(*lifecycle_sequence) {
        let resolved = matches!(
            &event,
            AgentEvent::InteractionRequested(request) if !registry.question_is_pending(&request.rpc_id)
        );
        if !resolved && client.events.send(event).is_err() {
            break;
        }
        *lifecycle_sequence = sequence;
    }
}

// One in-flight operation per session. Dropping the supervisor cancels all
// children, and departed registrations cancel their stale recovery requests.
async fn monitor_attached_content(client: CodexClient) {
    let mut interval = tokio::time::interval(ATTACHED_CONTENT_POLL_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut tasks =
        tokio::task::JoinSet::<(SessionId, Option<(u64, u64)>, tokio::time::Instant)>::new();
    let mut processed = HashMap::new();
    let mut next_read = HashMap::new();
    let mut content_changes = client
        .registry
        .as_ref()
        .map(crate::ClientRegistry::subscribe_content);
    let mut active = HashMap::<SessionId, tokio::task::AbortHandle>::new();
    let mut changes = client
        .registry
        .as_ref()
        .map(crate::ClientRegistry::subscribe);
    if let Some(changes) = &mut changes {
        changes.mark_changed();
    }
    loop {
        tokio::select! {
            () = client.connection.changed.notified() => {
                if let Some(registry) = &client.registry { registry.wake(); }
            }
            () = async { match &mut content_changes {
                Some(changes) => { let _ = changes.changed().await; }
                None => std::future::pending::<()>().await,
            }} => {}
            _ = interval.tick(), if client.registry.is_none() => {}
            () = async { match &mut changes {
                Some(changes) => { let _ = changes.changed().await; }
                None => std::future::pending::<()>().await,
            }} => {}
            Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                if let Ok((session, version, deadline)) = result {
                    if let Some(version) = version { processed.insert(session.clone(), version); }
                    next_read.insert(session, deadline);
                }
                if client.registry.is_none() {
                    continue;
                }
            }
        }
        let epoch = changes.as_ref().map(|changes| *changes.borrow());
        let versions = client
            .registry
            .as_ref()
            .map(crate::ClientRegistry::content_versions)
            .unwrap_or_default();
        active.retain(|_, task| !task.is_finished());
        let (pending, exited, candidates) = attached_content_sessions(&client).await;
        if candidates.is_empty() && active.is_empty() {
            continue;
        }
        let running = match discover_running_sessions(&client).await {
            Ok(running) => running,
            Err(error) => {
                tracing::warn!(%error, "failed to inspect attached Codex sessions");
                continue;
            }
        };
        let subscriptions = client.subscriptions.lock().await.clone();
        active.retain(|session, task| {
            if running.contains(session)
                && (candidates.contains(session) || subscriptions.contains(session))
            {
                true
            } else {
                task.abort();
                false
            }
        });
        processed.retain(|session, _| candidates.contains(session));
        next_read.retain(|session, _| candidates.contains(session));
        for session in candidates.intersection(&running) {
            let version =
                epoch.map(|epoch| (epoch, versions.get(session.as_str()).map_or(0, |v| v.0)));
            if version.is_some_and(|version| processed.get(session) == Some(&version)) {
                continue;
            }
            if active.contains_key(session) {
                continue;
            }
            if let Some(version) = version {
                processed.insert(session.clone(), version);
            }
            let session = session.clone();
            let worker = client.clone();
            let resume = exited.contains(&session);
            let recover = pending.contains(&session);
            let key = session.clone();
            let deadline = next_read.get(&session).copied();
            let task = tasks.spawn(refresh_attached_content(
                worker, session, resume, recover, deadline,
            ));
            active.insert(key, task);
        }
    }
}

async fn attached_content_sessions(
    client: &CodexClient,
) -> (HashSet<SessionId>, HashSet<SessionId>, HashSet<SessionId>) {
    let observed = client
        .observed
        .lock()
        .await
        .keys()
        .cloned()
        .collect::<HashSet<_>>();
    let pending = client.pending_resumes.lock().await.clone();
    let exited = client.exited_process_sessions.lock().await.clone();
    let candidates = observed
        .union(&pending)
        .cloned()
        .chain(exited.iter().cloned())
        .collect::<HashSet<_>>();
    (pending, exited, candidates)
}

async fn refresh_attached_content(
    worker: CodexClient,
    session: SessionId,
    resume: bool,
    recover: bool,
    deadline: Option<tokio::time::Instant>,
) -> (SessionId, Option<(u64, u64)>, tokio::time::Instant) {
    if worker.registry.is_some()
        && !resume
        && !recover
        && let Some(deadline) = deadline
    {
        tokio::time::sleep_until(deadline).await;
    }
    let version = worker.registry.as_ref().map(|registry| {
        (
            *registry.subscribe().borrow(),
            registry
                .content_versions()
                .get(session.as_str())
                .map_or(0, |v| v.0),
        )
    });
    let next = tokio::time::Instant::now() + Duration::from_millis(100);
    if resume {
        if let Err(error) = worker.resume_exited_session(&session).await {
            tracing::warn!(%error, %session, "failed to recover returned Codex session");
        }
    } else if recover {
        if let Err(error) = worker.recover_pending_session(&session).await {
            tracing::warn!(%error, %session, "failed to recover attached Codex session");
        }
    } else {
        worker.poll_observed_session(&session).await;
    }
    (session, version, next)
}

async fn monitor_background_turns(client: CodexClient) {
    let mut background = background::BackgroundTurns::new();
    let mut changes = client
        .registry
        .as_ref()
        .map(crate::ClientRegistry::subscribe);
    let mut prompts = client
        .registry
        .as_ref()
        .map(crate::ClientRegistry::subscribe_prompts);
    let mut boundaries = client
        .registry
        .as_ref()
        .map(crate::ClientRegistry::subscribe_background);
    let mut known = HashSet::new();
    let mut processed = HashMap::new();
    let mut enabled = false;
    if let Some(changes) = &mut changes {
        changes.mark_changed();
    }
    loop {
        tokio::select! {
            () = tokio::time::sleep(RUNNING_SESSION_POLL_INTERVAL), if client.registry.is_none() => {}
            () = async { match &mut changes {
                Some(changes) => { let _ = changes.changed().await; }
                None => std::future::pending::<()>().await,
            }} => {}
            event = async { match &mut prompts {
                Some(receiver) => receiver.recv().await,
                None => std::future::pending().await,
            }} => {
                if client.background_turn_notifications.load(Ordering::Relaxed)
                    && let Ok(event) = event {
                    background.forward_prompt(&client, event).await;
                }
                continue;
            }
            () = async { match &mut boundaries {
                Some(changes) => { let _ = changes.changed().await; }
                None => std::future::pending::<()>().await,
            }} => {}
        }
        if !client.background_turn_notifications.load(Ordering::Relaxed)
            || client
                .registry
                .as_ref()
                .is_some_and(|r| !r.mirror_is_ready())
        {
            enabled = false;
            continue;
        }
        let running = match discover_running_sessions(&client).await {
            Ok(running) => running,
            Err(error) => {
                tracing::warn!(%error, "failed to inspect background Codex sessions");
                continue;
            }
        };
        if let Some(registry) = &client.registry {
            let versions = registry.content_versions();
            let mut selected = running
                .symmetric_difference(&known)
                .cloned()
                .collect::<HashSet<_>>();
            if !enabled {
                selected.extend(running.iter().cloned());
            }
            for session in &running {
                let version = versions.get(session.as_str()).map_or(0, |v| v.1);
                if version != *processed.get(session).unwrap_or(&0) {
                    selected.insert(session.clone());
                }
                processed.insert(session.clone(), version);
            }
            processed.retain(|session, _| running.contains(session));
            background.poll_selected(&client, &running, &selected).await;
        } else {
            background.poll(&client, &running).await;
        }
        known = running;
        enabled = true;
    }
}

async fn wait_for_registration_change(
    registry: Option<&crate::ClientRegistry>,
    changes: &mut Option<tokio::sync::watch::Receiver<u64>>,
) {
    let Some(changes) = changes else {
        tokio::time::sleep(RUNNING_SESSION_POLL_INTERVAL).await;
        return;
    };
    if let Some(delay) = registry.and_then(crate::ClientRegistry::replacement_timeout) {
        let _ = tokio::time::timeout(delay, changes.changed()).await;
    } else {
        let _ = changes.changed().await;
    }
}

async fn monitor_running_sessions(client: CodexClient) {
    let mut lifecycle_sequence = 0;
    let mut question_generation = client.connection.generation.load(Ordering::Acquire);
    let mut missing_counts = HashMap::new();
    let mut cleanup = tokio::task::JoinSet::new();
    let mut registry_changes = client
        .registry
        .as_ref()
        .map(crate::ClientRegistry::subscribe);
    if let Some(changes) = &mut registry_changes {
        changes.mark_changed();
    }
    loop {
        wait_for_registration_change(client.registry.as_ref(), &mut registry_changes).await;
        if let Some(registry) = &client.registry {
            let generation = client.connection.generation.load(Ordering::Acquire);
            if !registry.mirror_is_ready() {
                continue;
            }
            if !registry.is_mirror() && generation != question_generation {
                registry.reset_questions();
                question_generation = generation;
            }
            forward_registry_events(&client, registry, &mut lifecycle_sequence);
        }
        let watched = client.process_sessions.lock().await.clone();
        if !client.background_turn_notifications.load(Ordering::Relaxed)
            && watched.is_empty()
            && client.topic_processes.lock().unwrap().is_empty()
            && client.pending_resumes.lock().await.is_empty()
        {
            continue;
        }
        let exited = client.exited_process_sessions.lock().await.clone();
        let mut online = watched.difference(&exited).cloned().collect::<HashSet<_>>();
        online.extend(
            client
                .topic_processes
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, state)| **state == TopicProcessState::Running)
                .map(|(session, _)| session.clone()),
        );
        let running = match discover_running_sessions(&client).await {
            Ok(running) => running,
            Err(error) => {
                tracing::warn!(%error, "failed to inspect running Codex sessions");
                continue;
            }
        };
        let departed = if let Some(registry) = &client.registry {
            online
                .difference(&running)
                .filter(|session| !registry.awaiting_replacement(session.as_str()))
                .cloned()
                .collect()
        } else {
            confirm_exited_sessions(&online, &running, &mut missing_counts)
        };
        // A replacement may arrive during discovery. Forward its lifecycle
        // before the old session's departure can clear the attachment.
        if let Some(registry) = &client.registry {
            forward_registry_events(&client, registry, &mut lifecycle_sequence);
        }
        for session in departed {
            let attached = watched.contains(&session);
            missing_counts.remove(&session);
            client.publish_detected_exit(&session, attached).await;
            if attached && !client.observed.lock().await.contains_key(&session) {
                let worker = client.clone();
                cleanup.spawn(async move {
                    if worker
                        .registry
                        .as_ref()
                        .is_some_and(|registry| registry.has_session(session.as_str()))
                    {
                        return;
                    }
                    if let Err(error) = worker
                        .request("thread/unsubscribe", json!({"threadId": session.as_str()}))
                        .await
                    {
                        tracing::warn!(%error, %session, "failed to release exited Codex session");
                    }
                });
            }
        }
        client.observe_running_topic_processes(&running);
        while cleanup.try_join_next().is_some() {}
    }
}

async fn discover_running_sessions(
    client: &CodexClient,
) -> Result<HashSet<SessionId>, ClientError> {
    if let Some(registry) = &client.registry {
        return Ok(registry
            .snapshot()
            .into_iter()
            .flat_map(|c| c.sessions)
            .map(SessionId::new)
            .collect());
    }
    let mut running = HashSet::new();
    let mut cursor = None;
    loop {
        let page = client.list_sessions(cursor, u32::MAX).await?;
        running.extend(page.sessions.into_iter().map(|session| session.id));
        cursor = page.next_cursor;
        if cursor.is_none() {
            return Ok(running);
        }
    }
}

/// A forwarding process must not initialize or subscribe as a CLI client.
pub async fn ensure_daemon(endpoint: &CodexEndpoint, command: &Path) -> anyhow::Result<()> {
    let timeout = DAEMON_START_TIMEOUT + DAEMON_READY_TIMEOUT + Duration::from_secs(5);
    match tokio::time::timeout(timeout, open_managed_socket(endpoint, command)).await? {
        Ok(_) => Ok(()),
        Err(ClientError::Connect(error)) => Err(error.into()),
        Err(error) => Err(error.into()),
    }
}

async fn connect_managed_socket(
    endpoint: &CodexEndpoint,
    command: &Path,
) -> Result<Socket, ClientError> {
    initialize_socket(open_managed_socket(endpoint, command).await?).await
}

async fn open_managed_socket(
    endpoint: &CodexEndpoint,
    command: &Path,
) -> Result<Socket, ClientError> {
    match open_transport(endpoint).await {
        Ok(websocket) => Ok(websocket),
        Err(ClientError::Connect(error))
            if endpoint.codex_home().is_some() && daemon_can_fix(&error) =>
        {
            tracing::info!(
                socket = %endpoint.socket_path().display(),
                command = %command.display(),
                "Codex app-server is unavailable; starting its managed daemon"
            );
            start_daemon(command).await?;
            wait_for_managed_socket(endpoint).await
        }
        Err(error) => Err(error),
    }
}

async fn start_daemon(command: &Path) -> Result<(), ClientError> {
    let mut process = Command::new(command);
    crate::login_environment::apply(&mut process)
        .await
        .map_err(ClientError::LoginEnvironment)?;
    process
        .args(["app-server", "daemon", "start"])
        .kill_on_drop(true);
    let output = tokio::time::timeout(DAEMON_START_TIMEOUT, process.output())
        .await
        .map_err(|_| ClientError::DaemonStartTimeout(command.to_owned()))?
        .map_err(|source| ClientError::DaemonStart {
            command: command.to_owned(),
            source,
        })?;
    if !output.status.success() {
        return Err(ClientError::DaemonStartFailed {
            command: command.to_owned(),
            status: output.status,
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(())
}

async fn wait_for_managed_socket(endpoint: &CodexEndpoint) -> Result<Socket, ClientError> {
    let deadline = tokio::time::Instant::now() + DAEMON_READY_TIMEOUT;
    loop {
        match open_transport(endpoint).await {
            Ok(websocket) => return Ok(websocket),
            Err(ClientError::Connect(error))
                if daemon_can_fix(&error) && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(DAEMON_READY_POLL_INTERVAL).await;
            }
            Err(error) => return Err(error),
        }
    }
}

fn daemon_can_fix(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
    )
}

async fn connect_socket(endpoint: &CodexEndpoint) -> Result<Socket, ClientError> {
    initialize_socket(open_transport(endpoint).await?).await
}

async fn open_transport(endpoint: &CodexEndpoint) -> Result<Socket, ClientError> {
    if endpoint.is_stdio() {
        return Err(ClientError::InvalidResponse(
            "stdio is a proxy client transport, not a shared upstream",
        ));
    }
    let (stream, url): (Box<dyn crate::proxy::IoStream>, String) = if endpoint.is_websocket() {
        let address = endpoint.address();
        let url =
            url::Url::parse(&address).map_err(|_| ClientError::InvalidResponse("WebSocket URL"))?;
        let host = crate::proxy::socket_host(&url)
            .map_err(|_| ClientError::InvalidResponse("WebSocket host"))?;
        let stream =
            tokio::net::TcpStream::connect((host.as_str(), url.port_or_known_default().unwrap()))
                .await?;
        (Box::new(stream), address)
    } else {
        (
            Box::new(UnixStream::connect(endpoint.socket_path()).await?),
            "ws://localhost/".into(),
        )
    };
    Ok(tokio_tungstenite::client_async(url, stream).await?.0)
}

async fn initialize_socket(mut websocket: Socket) -> Result<Socket, ClientError> {
    let initialize_id = 1;
    websocket
        .send(Message::Text(
            json!({
                "id": initialize_id,
                "method": "initialize",
                "params": {
                    "clientInfo": {
                        "name": "agentix",
                        "title": "Agentix",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "capabilities": {
                        "experimentalApi": true
                    }
                }
            })
            .to_string()
            .into(),
        ))
        .await?;
    wait_for_initialize(&mut websocket, initialize_id).await?;
    websocket
        .send(Message::Text(
            json!({"method": "initialized", "params": {}})
                .to_string()
                .into(),
        ))
        .await?;
    Ok(websocket)
}

fn page_running_sessions(
    sessions: &[SessionSummary],
    cursor: Option<&str>,
    limit: u32,
) -> Result<SessionPage, ClientError> {
    let start = cursor.map_or(Ok(0), |cursor| {
        cursor
            .strip_prefix("running:")
            .and_then(|offset| offset.parse::<usize>().ok())
            .ok_or(ClientError::InvalidCursor)
    })?;
    let end = start.saturating_add(limit as usize).min(sessions.len());
    let page = sessions
        .get(start..end)
        .ok_or(ClientError::InvalidCursor)?
        .to_vec();
    Ok(SessionPage {
        sessions: page,
        next_cursor: (end < sessions.len() && end > start).then(|| format!("running:{end}")),
    })
}

#[async_trait]
impl AgentAdapter for CodexClient {
    async fn set_native_session_switch(
        &self,
        session: &SessionId,
        client_id: &str,
        pending: bool,
    ) -> Result<(), AgentError> {
        if let Some(registry) = &self.registry
            && registry
                .request_switch(session.as_str(), client_id, pending)
                .await
        {
            Ok(())
        } else {
            Err(AgentError::Rejected(
                "The original Codex client changed".into(),
            ))
        }
    }
    async fn shutdown(&self) -> Result<(), AgentError> {
        CodexClient::shutdown(self)
            .await
            .map_err(|error| AgentError::Unavailable(error.to_string()))
    }

    async fn terminal_input(
        &self,
        session: &SessionId,
        new_session: bool,
        clear: Option<&str>,
    ) -> Result<Option<String>, AgentError> {
        // Ordinary prompts use the protocol, not terminal input.
        if !new_session {
            return Ok(None);
        }
        let owner = self.native_terminal_owner(session)?;
        self.workspace
            .codex_terminal_input(owner.pid, clear)
            .await
            .map_err(|e| AgentError::Rejected(e.to_string()))
    }
    async fn session_client_id(&self, session: &SessionId) -> Option<String> {
        Some(
            self.registry
                .as_ref()?
                .unique_owner(session.as_str())?
                .client_id,
        )
    }
    fn enable_terminal_interactions(&self) {
        self.terminal_interactions_enabled
            .store(true, Ordering::Release);
    }
    async fn terminal_interaction_target(
        &self,
        session: &SessionId,
    ) -> Option<agentix_domain::TerminalInteractionTarget> {
        self.native_terminal_owner(session).ok()
    }

    fn display_name(&self) -> &'static str {
        "Codex"
    }

    async fn is_subagent(&self, session_id: &SessionId) -> Result<bool, AgentError> {
        let thread = self
            .read_thread(session_id, false)
            .await
            .map_err(agent_error)?;
        Ok(thread_is_subagent(&thread))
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

    async fn list_sessions(
        &self,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<SessionPage, AgentError> {
        self.list_sessions(cursor, limit).await.map_err(agent_error)
    }

    async fn session_metadata(
        &self,
        session: &SessionId,
    ) -> Result<Vec<SessionSummary>, AgentError> {
        let thread = self
            .read_thread(session, false)
            .await
            .map_err(agent_error)?;
        Ok(vec![parse_session_summary(&thread).map_err(agent_error)?])
    }

    async fn read_turn_input(
        &self,
        session: &SessionId,
        turn_id: &str,
    ) -> Result<Option<String>, AgentError> {
        Ok(self
            .goal_inputs(session, HashSet::from([turn_id.to_owned()]), None)
            .await
            .remove(turn_id))
    }

    async fn read_history(
        &self,
        session_id: &SessionId,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<HistoryPage, AgentError> {
        if self.registry.is_some() && self.pending_resumes.lock().await.contains(session_id) {
            return Ok(HistoryPage {
                turns: Vec::new(),
                older_cursor: None,
                newer_cursor: None,
            });
        }
        match self.paged_history(session_id, cursor, limit).await {
            Ok(page) => Ok(page),
            Err(ClientError::Rpc { code: -32601, .. }) => self
                .stable_history(session_id, limit)
                .await
                .map_err(agent_error),
            Err(error)
                if is_thread_unmaterialized(&error)
                    && self.pending_resumes.lock().await.contains(session_id) =>
            {
                Ok(HistoryPage {
                    turns: Vec::new(),
                    older_cursor: None,
                    newer_cursor: None,
                })
            }
            Err(error) => Err(agent_error(error)),
        }
    }

    async fn watch_session_lifecycle(&self, session: &SessionId, exited: bool) {
        {
            let mut topics = self.topic_processes.lock().unwrap();
            let std::collections::hash_map::Entry::Vacant(watch) = topics.entry(session.clone())
            else {
                return;
            };
            let state = if exited {
                TopicProcessState::Exited
            } else if self
                .registry
                .as_ref()
                .is_some_and(|registry| registry.has_session(session.as_str()))
            {
                TopicProcessState::Running
            } else {
                // A restored topic may be observed before its client registers.
                TopicProcessState::Unobserved
            };
            watch.insert(state);
        }
        if let Some(registry) = &self.registry {
            registry.wake();
        }
    }

    async fn attach(&self, session_id: &SessionId) -> Result<(), AgentError> {
        if self.registry.is_none() {
            return self.attach_inner(session_id).await;
        }
        if let Ok(result) =
            tokio::time::timeout(Duration::from_secs(1), self.attach_inner(session_id)).await
        {
            if let Some(registry) = &self.registry {
                registry.wake();
            }
            result
        } else {
            self.ensure_registered(session_id)?;
            self.pending_resumes.lock().await.insert(session_id.clone());
            self.subscriptions.lock().await.insert(session_id.clone());
            self.process_sessions
                .lock()
                .await
                .insert(session_id.clone());
            self.exited_process_sessions.lock().await.remove(session_id);
            if let Some(registry) = &self.registry {
                registry.wake();
            }
            Ok(())
        }
    }

    async fn session_access(&self, session: &SessionId) -> agentix_domain::SessionAccess {
        if self.is_read_only(session).await {
            agentix_domain::SessionAccess::ReadOnly(
                agentix_domain::ReadOnlyReason::OwnedByOtherProcess,
            )
        } else {
            agentix_domain::SessionAccess::Writable
        }
    }

    async fn is_read_only(&self, session_id: &SessionId) -> bool {
        self.observed.lock().await.contains_key(session_id)
    }

    async fn unsubscribe(&self, session_id: &SessionId) -> Result<(), AgentError> {
        if let Some(client_id) = self.session_client_id(session_id).await {
            let _ = self
                .set_native_session_switch(session_id, &client_id, false)
                .await;
        }
        self.process_sessions.lock().await.remove(session_id);
        self.exited_process_sessions.lock().await.remove(session_id);
        if let Some(registry) = &self.registry {
            registry.wake();
        }
        if self.observed.lock().await.remove(session_id).is_some() {
            return Ok(());
        }
        self.subscriptions.lock().await.remove(session_id);
        self.pending_resumes.lock().await.remove(session_id);
        self.request(
            "thread/unsubscribe",
            json!({"threadId": session_id.as_str()}),
        )
        .await
        .map(|_| ())
        .map_err(agent_error)
    }

    async fn start_turn(&self, session_id: &SessionId, text: &str) -> Result<String, AgentError> {
        let result: TurnStartResult = decode_result(
            self.request(
                "turn/start",
                json!({
                    "threadId": session_id.as_str(),
                    "input": [{"type": "text", "text": text}]
                }),
            )
            .await
            .map_err(agent_error)?,
            "turn/start result",
        )
        .map_err(agent_error)?;
        let turn_id = result.turn.id;
        if let Err(error) = self.resume_pending_session(session_id).await {
            // The turn was accepted. Keep the pending subscription for the
            // background recovery loop without making the caller replay it.
            tracing::warn!(%error, %session_id, %turn_id,
                "failed to restore subscription after starting a turn");
        }
        Ok(turn_id)
    }

    async fn steer(
        &self,
        session_id: &SessionId,
        expected_turn_id: &str,
        text: &str,
    ) -> Result<String, AgentError> {
        let result: TurnSteerResult = decode_result(
            self.request(
                "turn/steer",
                json!({
                    "threadId": session_id.as_str(),
                    "expectedTurnId": expected_turn_id,
                    "input": [{"type": "text", "text": text}]
                }),
            )
            .await
            .map_err(agent_error)?,
            "turn/steer result",
        )
        .map_err(agent_error)?;
        Ok(result.turn_id)
    }

    async fn interrupt(&self, session_id: &SessionId, turn_id: &str) -> Result<(), AgentError> {
        self.request(
            "turn/interrupt",
            json!({"threadId": session_id.as_str(), "turnId": turn_id}),
        )
        .await
        .map(|_| ())
        .map_err(agent_error)
    }

    async fn resolve_interaction(&self, decision: InteractionDecision) -> Result<(), AgentError> {
        self.respond(decision.rpc_id, decision.response)
            .await
            .map_err(agent_error)
    }

    fn subscribe(&self) -> broadcast::Receiver<AgentEvent> {
        let subscriber = self.events.subscribe();
        if let Some(registry) = &self.registry {
            registry.wake();
        }
        subscriber
    }

    fn generation(&self) -> u64 {
        self.connection.generation.load(Ordering::Acquire)
    }
}

#[async_trait]
impl QueuedPromptPort for CodexClient {
    async fn queue_prompt(
        &self,
        session_id: &SessionId,
        text: &str,
        client_message_id: &str,
    ) -> Result<QueuedPrompt, AgentError> {
        let result: QueueAddResult = decode_result(
            self.request(
                "thread/queue/add",
                json!({
                    "threadId": session_id.as_str(),
                    "input": [{"type": "text", "text": text}],
                    "clientUserMessageId": client_message_id
                }),
            )
            .await
            .map_err(agent_error)?,
            "thread/queue/add result",
        )
        .map_err(agent_error)?;
        Ok(queued_prompt(result.queued_submission))
    }

    async fn list_queued_prompts(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<QueuedPrompt>, AgentError> {
        let mut cursor = None;
        let mut prompts = Vec::new();
        loop {
            let result = self
                .request(
                    "thread/queue/list",
                    json!({
                        "threadId": session_id.as_str(),
                        "cursor": cursor,
                        "limit": 100
                    }),
                )
                .await
                .map_err(agent_error)?;
            let page: QueueListResult =
                decode_result(result, "thread/queue/list result").map_err(agent_error)?;
            prompts.extend(page.data.into_iter().map(queued_prompt));
            let next_cursor = page.next_cursor;
            if next_cursor.is_none() {
                break;
            }
            if next_cursor == cursor {
                return Err(AgentError::Protocol(
                    "queue response repeated its cursor".into(),
                ));
            }
            cursor = next_cursor;
        }
        Ok(prompts)
    }
}

#[async_trait]
impl WorkspaceRuntimePort for CodexClient {
    fn multiplexer_kind(&self) -> agentix_domain::MultiplexerKind {
        self.workspace.kind()
    }
    fn default_directory(&self) -> String {
        self.workspace
            .default_directory()
            .to_string_lossy()
            .into_owned()
    }

    async fn resolve_directory(&self, input: &str, base: &str) -> Result<String, AgentError> {
        self.workspace
            .resolve_directory(input, base)
            .await
            .map_err(|e| AgentError::Rejected(e.to_string()))
    }
    async fn list_directories(
        &self,
        directory: &str,
        page: usize,
        show_hidden: bool,
    ) -> Result<agentix_domain::WorkspaceDirectoryPage, AgentError> {
        self.workspace
            .list_directories(directory, page, show_hidden)
            .await
            .map_err(|e| AgentError::Rejected(e.to_string()))
    }
    async fn snapshot(&self) -> Result<Option<MultiplexerSnapshot>, AgentError> {
        let sessions = self
            .list_sessions(None, 100)
            .await
            .map_err(agent_error)?
            .sessions;
        self.workspace
            .snapshot(&sessions)
            .await
            .map_err(|error| AgentError::Rejected(error.to_string()))
    }

    async fn mutate(
        &self,
        mutation: MultiplexerMutation,
    ) -> Result<MultiplexerMutationResult, AgentError> {
        let prepared = self
            .workspace
            .prepare(mutation)
            .await
            .map_err(|error| AgentError::Rejected(error.to_string()))?;
        let launch_agent = prepared.mutation.launch_agent;
        let known_sessions = if launch_agent {
            self.loaded_session_ids(None, None)
                .await
                .map_err(agent_error)?
                .0
                .into_iter()
                .collect()
        } else {
            HashSet::new()
        };
        let outcome = self
            .workspace
            .execute(&prepared)
            .await
            .map_err(|error| AgentError::Rejected(error.to_string()))?;
        let session = if launch_agent {
            let session = self
                .wait_for_workspace_session(&outcome.location, &known_sessions, &prepared.cwd)
                .await?;
            self.subscriptions.lock().await.insert(session.id.clone());
            self.process_sessions
                .lock()
                .await
                .insert(session.id.clone());
            self.pending_resumes.lock().await.insert(session.id.clone());
            Some(session)
        } else {
            None
        };
        let location = outcome.location;
        let message = if session.is_some() {
            format!(
                "Codex started in `{} · {} · {} ({}) · {}`.",
                location.multiplexer,
                location.session,
                location.window_index,
                location.window_name,
                location.pane_index
            )
        } else {
            format!(
                "Shell created in `{} · {} · {} ({}) · {}`.",
                location.multiplexer,
                location.session,
                location.window_index,
                location.window_name,
                location.pane_index
            )
        };
        Ok(MultiplexerMutationResult {
            pane_id: location.pane_id,
            message,
            session,
        })
    }
}

#[async_trait]
impl SessionControlPort for CodexClient {
    async fn run_session_command(
        &self,
        session_id: &SessionId,
        command: SessionCommand,
    ) -> Result<SessionCommandResult, AgentError> {
        if self.is_read_only(session_id).await {
            return Err(agent_error(ClientError::ReadOnlySession));
        }
        let result = match command {
            SessionCommand::New => return self.request_native_new(session_id).await,
            SessionCommand::Compact => self
                .request(
                    "thread/compact/start",
                    json!({"threadId": session_id.as_str()}),
                )
                .await
                .map(|_| {
                    SessionCommandResult::message("Codex · Compact", "Context compaction started.")
                }),
            SessionCommand::Fork => self.fork_thread(session_id).await,
            SessionCommand::Fast(enabled) => self.fast_command(session_id, enabled).await,
            SessionCommand::Clear(name) => self.clear_command(session_id, name).await,
            SessionCommand::Exit => return self.request_native_exit(session_id).await,
            SessionCommand::Diff => self.diff_command(session_id).await,
            SessionCommand::Rename(name) => self.rename_command(session_id, name).await,
            SessionCommand::Model(model) => self.model_command(session_id, model).await,
            SessionCommand::Reasoning(effort) => self.reasoning_command(session_id, effort).await,
            SessionCommand::Skills => self.skills_command(session_id).await,
            SessionCommand::Plan { enabled, .. } => self.plan_command(session_id, enabled).await,
            SessionCommand::Goal(command) => self.goal_command(session_id, command).await,
            SessionCommand::Review => self.review_command(session_id).await,
            SessionCommand::Status => self.status_command(session_id).await,
            SessionCommand::Mcp => self.mcp_command(session_id).await,
        };
        result.map_err(agent_error)
    }
}

async fn wait_for_initialize(
    websocket: &mut Socket,
    initialize_id: i64,
) -> Result<(), ClientError> {
    while let Some(frame) = websocket.next().await {
        let frame = frame?;
        let Message::Text(text) = frame else {
            continue;
        };
        let value: Value = serde_json::from_str(&text)
            .map_err(|_| ClientError::InvalidResponse("initialize JSON"))?;
        match decode_server_frame(&value)? {
            ServerMessage::Response { id, result } if id == json!(initialize_id) => {
                return result.map(|_| ()).map_err(|error| ClientError::Rpc {
                    code: error.code,
                    message: error.message,
                });
            }
            _ => {}
        }
    }
    Err(ClientError::ResponseClosed)
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn read_loop(
    mut reader: Reader,
    writer: Arc<Mutex<Writer>>,
    pending: Arc<StdMutex<PendingMap>>,
    subscriptions: Arc<Mutex<HashSet<SessionId>>>,
    completed_turns: Arc<Mutex<HashMap<SessionId, String>>>,
    token_usage: Arc<Mutex<HashMap<SessionId, Value>>>,
    events: broadcast::Sender<AgentEvent>,
    endpoint: CodexEndpoint,
    connection: Arc<ConnectionState>,
) {
    let mut usage_deltas = agentix_metrics::TokenDeltas::default();
    loop {
        usage_deltas.clear();
        let metric_connection = agentix_metrics::global().connected("codex");
        let disconnected_generation = connection.generation.load(Ordering::Acquire);
        let mut disconnect_reason = "Codex socket closed".to_owned();
        while let Some(frame) = reader.next().await {
            match frame {
                Ok(Message::Text(text)) => {
                    let Ok(value) = serde_json::from_str::<Value>(&text) else {
                        tracing::warn!("discarding malformed Codex JSON frame");
                        continue;
                    };
                    if value.get("method").and_then(Value::as_str)
                        == Some("thread/tokenUsage/updated")
                        && let Some(params) = value.get("params")
                        && let Some(thread_id) = params.get("threadId").and_then(Value::as_str)
                        && let Some(usage) = params.get("tokenUsage")
                    {
                        let total = &usage["total"];
                        usage_deltas.record(
                            agentix_metrics::global(),
                            thread_id,
                            agentix_metrics::Usage {
                                input: total["inputTokens"].as_u64(),
                                output: total["outputTokens"].as_u64(),
                                cached: total["cachedInputTokens"].as_u64(),
                            },
                        );
                        token_usage
                            .lock()
                            .await
                            .insert(SessionId::new(thread_id), usage.clone());
                    }
                    if let Some(question) = crate::protocol::async_question(&value) {
                        let _ = events.send(AgentEvent::InteractionRequested(question));
                    }
                    match decode_server_frame(&value) {
                        Ok(ServerMessage::Response { id, result }) => {
                            if let Some(id) = id.as_i64()
                                && let Some(sender) = pending.lock().unwrap().remove(&id)
                            {
                                let _ = sender.send(result);
                            }
                        }
                        Ok(ServerMessage::Event(event)) => {
                            if let AgentEvent::TurnCompleted {
                                session_id,
                                turn_id,
                                ..
                            } = &event
                            {
                                completed_turns
                                    .lock()
                                    .await
                                    .insert(SessionId::new(session_id), turn_id.clone());
                            }
                            let _ = events.send(event);
                        }
                        Ok(ServerMessage::Interaction(request)) => {
                            let _ = events.send(AgentEvent::InteractionRequested(request));
                        }
                        Ok(ServerMessage::Ignored) => {}
                        Err(error) => tracing::warn!(%error, "discarding invalid Codex frame"),
                    }
                }
                Ok(Message::Ping(payload)) => {
                    let _ = writer.lock().await.send(Message::Pong(payload)).await;
                }
                Ok(Message::Close(frame)) => {
                    disconnect_reason =
                        frame.map_or(disconnect_reason, |frame| frame.reason.to_string());
                    break;
                }
                Ok(_) => {}
                Err(error) => {
                    disconnect_reason = error.to_string();
                    break;
                }
            }
        }
        drop(metric_connection);
        pending.lock().unwrap().clear();
        let _ = events.send(AgentEvent::Disconnected {
            generation: disconnected_generation,
            reason: disconnect_reason,
        });

        let mut retry_delay = Duration::from_millis(100);
        let websocket = loop {
            match connect_socket(&endpoint).await {
                Ok(websocket) => break websocket,
                Err(error) => {
                    tracing::warn!(%error, ?retry_delay, "Codex reconnect failed");
                    tokio::time::sleep(retry_delay).await;
                    retry_delay = (retry_delay * 2).min(Duration::from_secs(5));
                }
            }
        };
        let (new_writer, new_reader) = websocket.split();
        let subscribed = subscriptions
            .lock()
            .await
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        {
            let mut active_writer = writer.lock().await;
            *active_writer = new_writer;
            for (index, session) in subscribed.iter().enumerate() {
                let id = -i64::try_from(index + 1).unwrap_or(i64::MAX);
                if let Err(error) = active_writer
                    .send(Message::Text(
                        json!({
                            "id": id,
                            "method": "thread/resume",
                            "params": thread_resume_params(session)
                        })
                        .to_string()
                        .into(),
                    ))
                    .await
                {
                    tracing::warn!(%error, session = %session, "failed to restore Codex subscription");
                }
            }
        }
        reader = new_reader;
        let connected_generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        connection
            .generation
            .store(connected_generation, Ordering::Release);
        connection.changed.notify_waiters();
        let _ = events.send(AgentEvent::Connected {
            generation: connected_generation,
        });
    }
}

fn thread_resume_params(session_id: &SessionId) -> Value {
    json!({
        "threadId": session_id.as_str(),
        "excludeTurns": true
    })
}

fn parse_session_summary(value: &Value) -> Result<SessionSummary, ClientError> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or(ClientError::InvalidResponse("thread id"))?;
    Ok(SessionSummary {
        id: SessionId::new(id),
        name: value.get("name").and_then(Value::as_str).map(str::to_owned),
        preview: value
            .get("preview")
            .and_then(Value::as_str)
            .map(str::to_owned),
        cwd: value.get("cwd").and_then(Value::as_str).map(str::to_owned),
        updated_at: value.get("updatedAt").and_then(Value::as_i64),
        status: parse_session_status(value.get("status")),
        terminal: None,
    })
}

fn queued_prompt(submission: QueuedSubmission) -> QueuedPrompt {
    let text = submission
        .input
        .into_iter()
        .filter(|item| item.kind == "text")
        .filter_map(|item| item.text)
        .collect::<Vec<_>>()
        .join("\n");
    QueuedPrompt {
        id: submission.id,
        text: if text.is_empty() {
            "[non-text input]".to_owned()
        } else {
            text
        },
    }
}

fn decode_result<T: DeserializeOwned>(value: Value, shape: &'static str) -> Result<T, ClientError> {
    serde_json::from_value(value).map_err(|_| ClientError::InvalidResponse(shape))
}

fn render_goal(goal: Option<&Value>) -> String {
    let Some(goal) = goal.filter(|goal| !goal.is_null()) else {
        return "No goal is set. Use `/goal <objective>` to create one.".into();
    };
    let objective = goal
        .get("objective")
        .and_then(Value::as_str)
        .unwrap_or("Unnamed goal");
    let status = goal
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let tokens = goal.get("tokensUsed").and_then(Value::as_i64).unwrap_or(0);
    let elapsed = goal
        .get("timeUsedSeconds")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let budget = goal
        .get("tokenBudget")
        .and_then(Value::as_i64)
        .map_or_else(|| "unlimited".into(), |budget| budget.to_string());
    format!(
        "**Objective:** {objective}\n**Status:** `{status}`\n**Usage:** {tokens} tokens · {elapsed}s\n**Budget:** {budget}"
    )
}

fn abbreviate_home(path: &str) -> String {
    let Ok(home) = std::env::var("HOME") else {
        return path.into();
    };
    if path == home {
        return "~".into();
    }
    path.strip_prefix(&format!("{home}/"))
        .map_or_else(|| path.into(), |suffix| format!("~/{suffix}"))
}

fn title_case(value: &str) -> String {
    let mut characters = value.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + characters.as_str()
    })
}

fn kebab_case(value: &str) -> String {
    let mut output = String::with_capacity(value.len() + 4);
    for character in value.chars() {
        if character.is_uppercase() {
            if !output.is_empty() {
                output.push('-');
            }
            output.extend(character.to_lowercase());
        } else {
            output.push(character);
        }
    }
    output
}

fn thread_is_subagent(thread: &Value) -> bool {
    thread
        .get("source")
        .and_then(Value::as_object)
        .is_some_and(|source| source.contains_key("subAgent"))
}

fn thread_has_rollout(thread: &Value) -> bool {
    if thread.get("ephemeral").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    match thread.get("path") {
        Some(Value::Null) => false,
        Some(Value::String(path)) => !path.is_empty(),
        _ => true,
    }
}

fn is_rollout_initializing(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Rpc { code: -32600, message }
            if message.starts_with("no rollout found for thread id ")
    )
}

fn is_thread_unmaterialized(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Rpc { code: -32600, message }
            if message.contains(" is not materialized yet")
    )
}

fn history_from_result(result: &Value) -> Result<HistoryPage, ClientError> {
    let data = result
        .get("data")
        .and_then(Value::as_array)
        .ok_or(ClientError::InvalidResponse("thread/turns/list data"))?;
    let mut turns = data
        .iter()
        .map(parse_turn_summary)
        .collect::<Result<Vec<_>, _>>()?;
    turns.reverse();
    Ok(HistoryPage {
        turns,
        older_cursor: result
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_owned),
        newer_cursor: result
            .get("backwardsCursor")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn parse_turn_summary(value: &Value) -> Result<TurnSummary, ClientError> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or(ClientError::InvalidResponse("turn id"))?;
    let mut user_text = Vec::new();
    let mut agent_text = Vec::new();
    let mut tools = Vec::new();
    let mut items = Vec::new();
    for item in value
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let summary = item_summary(item, "history")?;
        match summary.kind.as_str() {
            "userMessage" => user_text.extend(summary.text.clone()),
            "agentMessage" => agent_text.extend(summary.text.clone()),
            "commandExecution" | "fileChange" | "mcpToolCall" => tools.push(ToolSummary {
                kind: summary.kind.clone(),
                label: item
                    .get("command")
                    .map_or_else(|| summary.kind.clone(), std::string::ToString::to_string),
                status: summary.status.clone().unwrap_or_else(|| "unknown".into()),
            }),
            _ => {}
        }
        items.push(summary);
    }
    Ok(TurnSummary {
        id: id.to_owned(),
        status: parse_turn_status(value.get("status").and_then(Value::as_str)),
        user_text: (!user_text.is_empty()).then(|| user_text.join("\n")),
        agent_text: (!agent_text.is_empty()).then(|| agent_text.join("\n")),
        tools,
        items,
    })
}

fn request_timeout(method: &str) -> ClientError {
    tracing::warn!(target: "agentix::telemetry", backend = "codex", method,
        "backend request timed out");
    ClientError::Timeout
}

// Only reads and explicitly idempotent lifecycle requests may be retried when
// their response is lost. Unknown methods conservatively require reconciliation.
fn request_transport_error(method: &str, error: ClientError) -> ClientError {
    if matches!(
        method,
        "thread/read"
            | "thread/turns/list"
            | "thread/items/list"
            | "thread/loaded/list"
            | "thread/queue/list"
            | "thread/goal/get"
            | "model/list"
            | "skills/list"
            | "mcpServerStatus/list"
            | "account/rateLimits/read"
            | "thread/resume"
            | "thread/unsubscribe"
    ) {
        error
    } else {
        ClientError::Uncertain(Box::new(error))
    }
}

fn agent_error(error: ClientError) -> AgentError {
    match error {
        ClientError::Uncertain(error) => AgentError::Uncertain(error.to_string()),
        ClientError::Connect(error) => AgentError::Unavailable(error.to_string()),
        ClientError::ClientDisconnected(_) => AgentError::Unavailable(error.to_string()),
        ClientError::Rpc { code, message } => AgentError::Rejected(format!("{code}: {message}")),
        ClientError::NoRollout(_) | ClientError::ReadOnlySession => {
            AgentError::Rejected(error.to_string())
        }
        other => AgentError::Protocol(other.to_string()),
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn request_timeout_records_backend_and_method_without_payload() {
        let output = tempfile::NamedTempFile::new().unwrap();
        let writer = output.reopen().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(move || writer.try_clone().unwrap())
            .finish();
        let error =
            tracing::subscriber::with_default(subscriber, || super::request_timeout("turn/start"));
        assert!(matches!(error, super::ClientError::Timeout));
        let log = std::fs::read_to_string(output.path()).unwrap();
        assert!(log.contains("backend request timed out"), "{log}");
        assert!(log.contains("backend=\"codex\""), "{log}");
        assert!(log.contains("method=\"turn/start\""), "{log}");
    }
    use std::time::Duration;

    use agentix_domain::{AgentAdapter, AgentEvent, SessionId};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use tempfile::tempdir;
    use tokio::net::UnixListener;
    use tokio_tungstenite::tungstenite::Message;

    use super::CodexClient;
    use crate::CodexEndpoint;

    struct UnansweredRequest {
        client: std::sync::Arc<CodexClient>,
        request: tokio::task::JoinHandle<Result<Value, super::ClientError>>,
        server: tokio::task::JoinHandle<()>,
    }

    async fn unanswered_request(method: &'static str) -> UnansweredRequest {
        let directory = tempdir().unwrap();
        let socket = directory.path().join("codex.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (received, ready) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let _directory = directory;
            let (stream, _) = listener.accept().await.unwrap();
            let mut websocket = tokio_tungstenite::accept_async(stream).await.unwrap();
            initialize(&mut websocket).await;
            let request = next_json(&mut websocket).await;
            assert_eq!(request["method"], method);
            received.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        let client = std::sync::Arc::new(
            CodexClient::connect(CodexEndpoint::from_socket_path(&socket).unwrap())
                .await
                .unwrap(),
        );
        let request = tokio::spawn({
            let client = client.clone();
            async move { client.request(method, json!({"threadId":"test"})).await }
        });
        ready.await.unwrap();
        UnansweredRequest {
            client,
            request,
            server,
        }
    }

    #[tokio::test]
    async fn cancelled_requests_release_pending_response_slots() {
        let UnansweredRequest {
            client,
            request,
            server,
        } = unanswered_request("turn/start").await;
        assert_eq!(client.pending.lock().unwrap().len(), 1);
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        server.abort();
        assert!(
            client.pending.lock().unwrap().is_empty(),
            "cancelled RPC retained its pending response"
        );
    }

    #[tokio::test]
    async fn timed_out_requests_release_pending_response_slots() {
        let UnansweredRequest {
            client,
            request,
            server,
        } = unanswered_request("thread/read").await;
        let pending_ids: Vec<_> = client.pending.lock().unwrap().keys().copied().collect();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(31)).await;
        assert!(request.await.unwrap().is_err());
        server.abort();
        assert!(
            pending_ids
                .iter()
                .all(|id| !client.pending.lock().unwrap().contains_key(id)),
            "timed out RPC retained its pending response"
        );
    }

    #[tokio::test]
    async fn request_deadline_includes_waiting_for_the_writer() {
        let UnansweredRequest {
            client,
            request,
            server,
        } = unanswered_request("thread/read").await;
        request.abort();
        let _ = request.await;
        let _writer = client.writer.lock().await;
        tokio::time::pause();
        let request = tokio::spawn({
            let client = client.clone();
            async move { client.request("turn/start", json!({})).await }
        });
        tokio::task::yield_now().await;
        let pending_ids: Vec<_> = client.pending.lock().unwrap().keys().copied().collect();
        tokio::time::advance(Duration::from_secs(31)).await;
        tokio::task::yield_now().await;
        server.abort();
        assert!(
            request.is_finished(),
            "writer contention bypassed the request deadline"
        );
        assert!(matches!(
            request.await.unwrap(),
            Err(super::ClientError::Timeout)
        ));
        assert!(
            pending_ids
                .iter()
                .all(|id| !client.pending.lock().unwrap().contains_key(id))
        );
    }

    #[tokio::test]
    async fn lost_mutation_responses_have_uncertain_outcomes() {
        for method in ["turn/start", "thread/queue/add", "unknown/change"] {
            for timeout in [false, true] {
                let UnansweredRequest {
                    client: _,
                    request,
                    server,
                } = unanswered_request(method).await;
                if timeout {
                    tokio::time::pause();
                    tokio::time::advance(Duration::from_secs(31)).await;
                } else {
                    server.abort();
                }
                let error = super::agent_error(request.await.unwrap().unwrap_err());
                server.abort();
                if timeout {
                    tokio::time::resume();
                }
                assert!(
                    matches!(error, agentix_domain::AgentError::Uncertain(_)),
                    "{method}: {error}"
                );
            }
        }
    }

    #[tokio::test]
    async fn lost_read_and_resume_responses_remain_retryable() {
        for method in ["thread/read", "thread/resume"] {
            let UnansweredRequest {
                client: _,
                request,
                server,
            } = unanswered_request(method).await;
            server.abort();
            assert!(matches!(
                request.await.unwrap(),
                Err(super::ClientError::ResponseClosed)
            ));
        }
    }

    #[test]
    fn session_poll_interval_is_ten_seconds() {
        assert_eq!(
            super::RUNNING_SESSION_POLL_INTERVAL,
            Duration::from_secs(10)
        );
    }

    #[tokio::test]
    async fn streamed_completions_retain_only_one_turn_per_session() {
        let directory = tempdir().unwrap();
        let socket = directory.path().join("codex.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut websocket = tokio_tungstenite::accept_async(stream).await.unwrap();
            initialize(&mut websocket).await;
            let ready = next_json(&mut websocket).await;
            send_result(&mut websocket, &ready["id"], json!({})).await;
            for index in 0..100 {
                websocket.send(Message::Text(json!({
                    "method": "turn/completed",
                    "params": {
                        "threadId": "thr_many",
                        "turn": {"id": format!("turn_{index}"), "status": "completed", "items": []}
                    }
                }).to_string().into())).await.unwrap();
            }
            // Keep the socket open until the client has consumed every event.
            let _ = next_json(&mut websocket).await;
        });
        let client = CodexClient::connect(CodexEndpoint::from_socket_path(&socket).unwrap())
            .await
            .unwrap();
        let mut events = client.subscribe();
        client.request("mock/ready", json!({})).await.unwrap();
        for _ in 0..100 {
            let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(event, AgentEvent::TurnCompleted { .. }));
        }
        let completed = client.completed_turns.lock().await;
        assert_eq!(completed.len(), 1);
        assert_eq!(
            completed
                .get(&SessionId::new("thr_many"))
                .map(String::as_str),
            Some("turn_99")
        );
        server.abort();
    }

    #[tokio::test]
    async fn first_turn_resumes_a_provisionally_attached_empty_session() {
        let directory = tempdir().unwrap();
        let socket = directory.path().join("codex.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut websocket = tokio_tungstenite::accept_async(stream).await.unwrap();
            initialize(&mut websocket).await;

            let start = next_json(&mut websocket).await;
            assert_eq!(start["method"], "turn/start");
            send_result(
                &mut websocket,
                &start["id"],
                json!({"turn": {"id": "turn_first"}}),
            )
            .await;

            let first_resume = next_json(&mut websocket).await;
            assert_eq!(first_resume["method"], "thread/resume");
            assert_eq!(first_resume["params"]["excludeTurns"], true);
            send_error(
                &mut websocket,
                &first_resume["id"],
                -32600,
                "no rollout found for thread id thr_empty",
            )
            .await;

            let second_resume = next_json(&mut websocket).await;
            assert_eq!(second_resume["method"], "thread/resume");
            assert_eq!(second_resume["params"]["excludeTurns"], true);
            send_result(&mut websocket, &second_resume["id"], json!({})).await;
        });

        // This unit test exercises foreground recovery only. An empty registry
        // excludes background discovery without relying on the monitor timer.
        let mut client = CodexClient::connect_with_registry(
            CodexEndpoint::from_socket_path(&socket).unwrap(),
            std::path::Path::new("codex"),
            directory.path(),
            false,
            crate::ClientRegistry::default(),
        )
        .await
        .unwrap();
        // Exercise the direct foreground API; monitor clones keep the empty registry.
        client.registry = None;
        let session = SessionId::new("thr_empty");
        client.pending_resumes.lock().await.insert(session.clone());

        assert_eq!(
            client.start_turn(&session, "hello").await.unwrap(),
            "turn_first"
        );
        assert!(!client.pending_resumes.lock().await.contains(&session));
        tokio::time::timeout(Duration::from_secs(1), server)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn accepted_turn_survives_subscription_recovery_failure() {
        let directory = tempdir().unwrap();
        let socket = directory.path().join("codex.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut websocket = tokio_tungstenite::accept_async(stream).await.unwrap();
            initialize(&mut websocket).await;

            let start = next_json(&mut websocket).await;
            assert_eq!(start["method"], "turn/start");
            send_result(
                &mut websocket,
                &start["id"],
                json!({"turn": {"id": "turn_first"}}),
            )
            .await;

            let first_resume = next_json(&mut websocket).await;
            assert_eq!(first_resume["method"], "thread/resume");
            assert_eq!(first_resume["params"]["excludeTurns"], true);
            send_error(
                &mut websocket,
                &first_resume["id"],
                -32600,
                "temporary subscription failure",
            )
            .await;

            let second_resume = next_json(&mut websocket).await;
            assert_eq!(second_resume["method"], "thread/resume");
            assert_eq!(second_resume["params"]["excludeTurns"], true);
            send_result(&mut websocket, &second_resume["id"], json!({})).await;
        });

        let mut client = CodexClient::connect_with_registry(
            CodexEndpoint::from_socket_path(&socket).unwrap(),
            std::path::Path::new("codex"),
            directory.path(),
            false,
            crate::ClientRegistry::default(),
        )
        .await
        .unwrap();
        // Exercise the direct foreground API; monitor clones keep the empty registry.
        client.registry = None;
        let session = SessionId::new("thr_empty");
        client.pending_resumes.lock().await.insert(session.clone());

        assert_eq!(
            client.start_turn(&session, "hello").await.unwrap(),
            "turn_first"
        );
        assert!(client.pending_resumes.lock().await.contains(&session));
        assert!(client.try_resume_pending_session(&session).await.unwrap());
        assert!(!client.pending_resumes.lock().await.contains(&session));
        tokio::time::timeout(Duration::from_secs(1), server)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn unsubscribe_stops_process_watching_even_if_upstream_already_unsubscribed() {
        let directory = tempdir().unwrap();
        let socket = directory.path().join("codex.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut websocket = tokio_tungstenite::accept_async(stream).await.unwrap();
            initialize(&mut websocket).await;
            let unsubscribe = next_json(&mut websocket).await;
            assert_eq!(unsubscribe["method"], "thread/unsubscribe");
            send_error(
                &mut websocket,
                &unsubscribe["id"],
                -32600,
                "thread is not subscribed",
            )
            .await;
        });

        let client = CodexClient::connect_with_registry(
            CodexEndpoint::from_socket_path(&socket).unwrap(),
            std::path::Path::new("codex"),
            directory.path(),
            false,
            crate::ClientRegistry::default(),
        )
        .await
        .unwrap();
        let session = SessionId::new("thr_exited");
        client.subscriptions.lock().await.insert(session.clone());
        client.process_sessions.lock().await.insert(session.clone());
        client
            .exited_process_sessions
            .lock()
            .await
            .insert(session.clone());
        client.pending_resumes.lock().await.insert(session.clone());

        assert!(client.unsubscribe(&session).await.is_err());
        assert!(!client.subscriptions.lock().await.contains(&session));
        assert!(!client.process_sessions.lock().await.contains(&session));
        assert!(
            !client
                .exited_process_sessions
                .lock()
                .await
                .contains(&session)
        );
        assert!(!client.pending_resumes.lock().await.contains(&session));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn resumed_empty_session_restores_a_provisional_subscription() {
        let directory = tempdir().unwrap();
        let socket = directory.path().join("codex.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut websocket = tokio_tungstenite::accept_async(stream).await.unwrap();
            initialize(&mut websocket).await;
            let resume = next_json(&mut websocket).await;
            assert_eq!(resume["method"], "thread/resume");
            send_error(
                &mut websocket,
                &resume["id"],
                -32600,
                "no rollout found for thread id thr_empty",
            )
            .await;
        });

        let client = CodexClient::connect(CodexEndpoint::from_socket_path(&socket).unwrap())
            .await
            .unwrap();
        let session = SessionId::new("thr_empty");
        client
            .exited_process_sessions
            .lock()
            .await
            .insert(session.clone());
        let mut events = client.subscribe();

        assert!(client.resume_exited_session(&session).await.unwrap());
        assert!(client.subscriptions.lock().await.contains(&session));
        assert!(client.pending_resumes.lock().await.contains(&session));
        assert!(
            !client
                .exited_process_sessions
                .lock()
                .await
                .contains(&session)
        );
        loop {
            if events.recv().await.unwrap()
                == (AgentEvent::SessionResumed {
                    session_id: "thr_empty".into(),
                })
            {
                break;
            }
        }
        server.await.unwrap();
    }

    async fn initialize<S>(websocket: &mut tokio_tungstenite::WebSocketStream<S>)
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        let initialize = next_json(websocket).await;
        send_result(websocket, &initialize["id"], json!({})).await;
        assert_eq!(next_json(websocket).await["method"], "initialized");
    }

    async fn next_json<S>(websocket: &mut tokio_tungstenite::WebSocketStream<S>) -> Value
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        let message = websocket.next().await.unwrap().unwrap();
        serde_json::from_str(message.to_text().unwrap()).unwrap()
    }

    async fn send_result<S>(
        websocket: &mut tokio_tungstenite::WebSocketStream<S>,
        id: &Value,
        result: Value,
    ) where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        websocket
            .send(Message::Text(
                json!({"id": id, "result": result}).to_string().into(),
            ))
            .await
            .unwrap();
    }

    async fn send_error<S>(
        websocket: &mut tokio_tungstenite::WebSocketStream<S>,
        id: &Value,
        code: i64,
        message: &str,
    ) where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        websocket
            .send(Message::Text(
                json!({"id": id, "error": {"code": code, "message": message}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
    }
}

#[cfg(all(test, unix))]
mod lifecycle_tests;

#[cfg(all(test, unix))]
#[path = "../tests/support/mod.rs"]
#[allow(dead_code)]
mod test_support;
