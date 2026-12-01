mod background_completions;
mod card_writes;
pub use background_completions::BackgroundCompletionStatistics;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use thiserror::Error;
use tokio::time::Instant;
use uuid::Uuid;

mod cold_turns;
mod input_recovery;
mod pending_prompts;
mod prompt_feedback;
pub use input_recovery::RecoveredInput;
pub use pending_prompts::{CardDelivered, PromptAcknowledged, QueuedInput};
mod coordinator;
mod dispatch;
mod output_buffer;
pub use dispatch::{EngineDispatchSnapshot, EngineResource, EngineWork};
mod interaction_flows;
mod presentation;
mod question_flows;
pub use presentation::{command_menu, command_menu_for};
mod attachment_history;
mod command_menus;
mod session_flows;
mod session_service;
mod session_switch;
mod startup;
mod subscription_cleanup;
mod topic_titles;
pub use subscription_cleanup::Reattachment;
mod issue_flows;
mod task_board;
mod terminal_input;
mod turn_flows;
mod workspace_directories;
mod workspace_flows;
mod workspace_picker;
use workspace_directories::{DirectoryAction, DirectoryDraft};

use presentation::{
    background_completion_body, completed_input_body, decision_label, display_workspace,
    history_views, input_progress_body, input_questions, input_response, is_shell_command,
    live_turn_view, markdown_quote, multiplexer_root_body, multiplexer_window_body, plural,
    session_display_label, session_status_label, short_identifier, turn_status_label,
};
use session_service::{RestoredBindingStatus, SessionService};

use task_board::{
    IssueAction, IssueProjectIntent, TaskAction, TaskBoardService, TaskBoardUi, TaskBrowse,
};

use coordinator::{InteractionCoordinator, MultiplexerController, TurnCoordinator};

use crate::{
    ActionButton, ActionScope, ActionStyle, AgentAdapter, AgentCommand, AgentError, AgentEvent,
    AttachOutcome, ChannelAdapter, ChannelError, ChannelKind, ConversationRef, DeliveryClass,
    EventImportance, HistoryPage, InboundEnvelope, InboundPayload, InteractionDecision,
    InteractionKind, InteractionRequest, ItemSummary, MessageRef, MultiplexerMutation,
    MultiplexerSession, MultiplexerSnapshot, MultiplexerTarget, MultiplexerWindow, OutboundView,
    PaneSplitDirection, ParsedInput, SessionCommand, SessionCommandChoice, SessionId,
    SessionStatus, SqliteState, TurnStatus, TurnSummary, ViewStatus, parse_input,
};
use agentix_storage::StoredTurnView;

fn notification_now() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(i64::MAX)
}

#[derive(Debug, Error)]
pub enum EngineError {
    #[error(transparent)]
    Agent(#[from] AgentError),
    #[error(transparent)]
    Channel(#[from] ChannelError),
    #[error("state storage failed: {0}")]
    State(#[from] agentix_storage::StorageError),
    #[error("no channel adapter is configured for {0}")]
    MissingChannel(ChannelKind),
    #[error("no agent session is attached to this conversation")]
    NoCurrentSession,
    #[error("input is invalid: {0}")]
    InvalidInput(String),
    #[error("the action is invalid, expired, or belongs to a different conversation")]
    InvalidAction,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct TurnOutputItem {
    #[serde(default)]
    active: bool,
    #[serde(default)]
    summary_fallback: bool,
    id: Option<String>,
    text: String,
    process: bool,
}

#[derive(Debug, Clone, Default)]
struct TurnBuffer {
    answer_complete: bool,
    final_card_delivered: bool,
    user_text: String,
    agent_text: String,
    output_items: Vec<TurnOutputItem>,
    status: TurnStatus,
    started_at: Option<Instant>,
    rendered_elapsed_seconds: Option<u64>,
    terminal_elapsed: Option<Duration>,
}

impl TurnBuffer {
    fn ensure_started(&mut self) {
        self.started_at.get_or_insert_with(Instant::now);
    }

    fn set_status(&mut self, status: TurnStatus) {
        if matches!(
            status,
            TurnStatus::Completed | TurnStatus::Interrupted | TurnStatus::Failed
        ) {
            if self.terminal_elapsed.is_none() {
                self.terminal_elapsed = self.elapsed();
            }
        } else {
            self.terminal_elapsed = None;
        }
        self.status = status;
    }

    fn elapsed(&self) -> Option<Duration> {
        if let Some(elapsed) = self.terminal_elapsed {
            return Some(elapsed);
        }
        self.started_at
            .map(|started_at| Instant::now().saturating_duration_since(started_at))
    }

    fn elapsed_seconds(&self) -> Option<u64> {
        self.elapsed().map(|elapsed| elapsed.as_secs())
    }
}

#[derive(Debug, Clone)]
enum UiAction {
    WorkspacePicker {
        action: Box<UiAction>,
        picker: workspace_picker::Picker,
    },
    TerminalInput {
        session_id: SessionId,
        client_id: String,
        draft: String,
        prompt: Option<String>,
        confirm: bool,
    },
    Task(TaskAction),
    Issue(IssueAction),
    TaskBrowse(TaskBrowse),
    CreateTopic {
        session: SessionId,
        picker: workspace_picker::Picker,
    },
    ReviewTopic(SessionId),
    Attach(SessionId),
    AttachFromPicker {
        session_id: SessionId,
        messages: Arc<tokio::sync::Mutex<Vec<MessageRef>>>,
    },
    QueueControl {
        session_id: SessionId,
        action: String,
    },
    Stop {
        session_id: SessionId,
        turn_id: String,
    },
    Resolve {
        interaction: InteractionKey,
        decision: InteractionDecision,
    },
    BeginInput(InteractionKey),
    SelectInput {
        interaction: InteractionKey,
        answer: String,
    },
    BeginCustomInput(InteractionKey),
    SubmitInput(InteractionKey),
    SessionCommand {
        session_id: SessionId,
        command: SessionCommand,
    },
    Multiplexer(Option<crate::AgentKind>, MultiplexerUiAction),
    MultiplexerLaunch(Option<crate::AgentKind>, String),
}

impl UiAction {
    fn targets_session(&self, session_id: &SessionId) -> bool {
        match self {
            Self::WorkspacePicker { action, .. } => action.targets_session(session_id),
            Self::TerminalInput {
                session_id: target, ..
            }
            | Self::ReviewTopic(target)
            | Self::CreateTopic {
                session: target, ..
            }
            | Self::Attach(target)
            | Self::AttachFromPicker {
                session_id: target, ..
            }
            | Self::Stop {
                session_id: target, ..
            }
            | Self::QueueControl {
                session_id: target, ..
            }
            | Self::SessionCommand {
                session_id: target, ..
            } => target == session_id,
            Self::Resolve { interaction, .. }
            | Self::BeginInput(interaction)
            | Self::SelectInput { interaction, .. }
            | Self::SubmitInput(interaction)
            | Self::BeginCustomInput(interaction) => &interaction.session_id == session_id,
            Self::Multiplexer(..) | Self::MultiplexerLaunch(..) | Self::TaskBrowse(_) => false,
            Self::Issue(action) => action.session_id.as_ref() == Some(session_id),
            Self::Task(action) => &action.session_id == session_id,
        }
    }
}

#[derive(Debug, Clone)]
enum MultiplexerUiAction {
    ShowRoot,
    ShowSession {
        session_id: String,
    },
    ShowWindow {
        session_id: String,
        window_id: String,
    },
    ChooseAgent {
        pane_id: String,
    },
    BeginCreate(MultiplexerMutation),
    Directory {
        id: String,
        action: DirectoryAction,
    },
}

#[derive(Debug, Clone)]
struct PendingInteractionView {
    rpc_id: Value,
    session_switch_client: Option<String>,
    terminal_cancelable: bool,
    message: MessageRef,
    view: OutboundView,
    action_group: String,
    input: Option<InputProgress>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct InteractionKey {
    session_id: SessionId,
    request_id: String,
}

#[derive(Debug, Clone)]
struct InputProgress {
    questions: Vec<InputQuestion>,
    reject_rpc_id: Option<Value>,
    answers: Vec<Option<Vec<String>>>,
    current: usize,
}

// Independent field constraints from native forms, not mutually exclusive states.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
struct InputQuestion {
    id: String,
    header: String,
    question: String,
    options: Vec<InputOption>,
    secret: bool,
    multiple: bool,
    required: bool,
    custom: bool,
}

#[derive(Debug, Clone)]
struct InputOption {
    label: String,
    description: String,
}

#[derive(Debug, Clone, Copy)]
enum HistoryPresentation {
    Attached,
    History,
}

#[derive(Debug, Clone)]
enum PendingSessionInput {
    Rename(SessionId),
}

/// IM updates prepared during durable state restoration.
/// Deliver these after starting the service to keep IM latency off the startup path.
#[derive(Default)]
pub struct RestoredBindings {
    bindings: Vec<RestoredBinding>,
    retired_flat_chats: Vec<ConversationRef>,
    topic_sessions: HashSet<SessionId>,
    turns: Vec<RestoredTurn>,
}

/// Owned IM effects prepared after durable shutdown state has been saved.
pub struct ShutdownNotification {
    conversation: ConversationRef,
    reset_binding: bool,
    turn_views: Vec<(MessageRef, OutboundView)>,
    offline_notice: Option<(startup::ServiceRecipient, OutboundView)>,
}

struct RestoredBinding {
    conversation: ConversationRef,
    session: SessionId,
    status: RestoredBindingStatus,
    epoch: u64,
}

struct RestoredTurn {
    conversation: ConversationRef,
    session: SessionId,
    turn: String,
    epoch: u64,
}

impl RestoredBindings {
    #[must_use]
    pub fn restored_count(&self) -> usize {
        self.bindings
            .iter()
            .filter(|binding| binding.status != RestoredBindingStatus::Detached)
            .count()
    }
}

pub struct Engine {
    tasks: TaskBoardService,
    agent: Arc<dyn AgentAdapter>,
    operations: crate::SessionOperations,
    state: SqliteState,
    transports: HashMap<ChannelKind, Arc<dyn ChannelAdapter>>,
    delivery_channels: HashMap<ChannelKind, Arc<dyn ChannelAdapter>>,
    card_writes: Arc<card_writes::CardWrites>,
    sessions: Arc<SessionService>,
    menus: Arc<command_menus::CommandMenus>,
    turns: Arc<TurnCoordinator>,
    background: Arc<background_completions::BackgroundCompletions>,
    interactions: Arc<InteractionCoordinator>,
    multiplexer: Arc<MultiplexerController>,
    multiplexer_kind: crate::MultiplexerKind,
    multiplexer_enabled: bool,
    background_turn_notifications: bool,
    output: crate::OutputConfig,
}

impl Engine {
    fn require_multiplexer(&self, kind: crate::MultiplexerKind) -> Result<(), EngineError> {
        if !self.multiplexer_enabled {
            return Err(EngineError::InvalidInput(
                "Terminal multiplexer is unavailable".into(),
            ));
        }
        if kind != self.multiplexer_kind {
            return Err(EngineError::InvalidInput(format!(
                "This service uses {}; use /{}",
                self.multiplexer_kind, self.multiplexer_kind
            )));
        }
        Ok(())
    }

    #[must_use]
    pub fn with_multiplexer_kind(
        mut self,
        kind: impl Into<Option<crate::MultiplexerKind>>,
    ) -> Self {
        let kind = kind.into();
        self.multiplexer_enabled = kind.is_some();
        self.multiplexer_kind = kind.unwrap_or_default();
        self
    }
    #[must_use]
    pub fn new(
        agent: Arc<dyn AgentAdapter>,
        state: SqliteState,
        channels: Vec<Arc<dyn ChannelAdapter>>,
    ) -> Self {
        let multiplexer = MultiplexerController::new(agent.capabilities().workspace_runtime);
        let card_writes = Arc::new(card_writes::CardWrites::default());
        let delivery_channels = channels
            .iter()
            .map(|channel| {
                (
                    channel.kind(),
                    card_writes::OrderedChannel::wrap(channel.clone(), card_writes.clone()),
                )
            })
            .collect();
        let transports: HashMap<_, _> = channels
            .into_iter()
            .map(|channel| (channel.kind(), channel))
            .collect();
        let engine_state = state.clone();
        let sessions = SessionService::new(state).with_topic_channels(transports.clone());
        Self {
            card_writes,
            delivery_channels,
            tasks: TaskBoardService::new(None, engine_state.clone()),
            operations: crate::SessionOperations::new(agent.clone()),
            agent,
            state: engine_state,
            transports,
            sessions: Arc::new(sessions),
            menus: Arc::new(command_menus::CommandMenus::default()),
            turns: Arc::new(TurnCoordinator::default()),
            background: Arc::default(),
            interactions: Arc::new(InteractionCoordinator::default()),
            multiplexer: Arc::new(multiplexer),
            multiplexer_kind: agentix_domain::MultiplexerKind::default(),
            multiplexer_enabled: true,
            background_turn_notifications: true,
            output: crate::OutputConfig::default(),
        }
    }

    #[must_use]
    pub fn agent_adapter(&self) -> Arc<dyn AgentAdapter> {
        self.agent.clone()
    }

    /// Share live coordination state with a new configuration snapshot that uses the same storage.
    pub fn inherit_runtime(&mut self, previous: &Self) {
        self.card_writes = previous.card_writes.clone();
        self.delivery_channels = self
            .transports
            .iter()
            .map(|(kind, channel)| {
                (
                    *kind,
                    card_writes::OrderedChannel::wrap(channel.clone(), self.card_writes.clone()),
                )
            })
            .collect();
        let compatible = self.background_turn_notifications
            == previous.background_turn_notifications
            && self.output.show_reasoning == previous.output.show_reasoning
            && self.output.show_tool_calls == previous.output.show_tool_calls
            && Arc::ptr_eq(&self.agent, &previous.agent)
            && self.transports.len() == previous.transports.len()
            && self.transports.iter().all(|(kind, channel)| {
                previous
                    .transports
                    .get(kind)
                    .is_some_and(|old| Arc::ptr_eq(channel, old))
            });
        if compatible {
            self.background = previous.background.clone();
        } else {
            previous.background.cancel();
        }
        self.sessions = previous.sessions.clone();
        self.sessions
            .topic_titles
            .replace_channels(self.transports.clone());
        self.menus = previous.menus.clone();
        self.turns = previous.turns.clone();
        self.interactions = previous.interactions.clone();
        self.multiplexer = previous.multiplexer.clone();
        self.tasks.inherit_runtime(&previous.tasks);
    }

    #[must_use]
    pub fn with_output(mut self, output: crate::OutputConfig) -> Self {
        self.output = output;
        self.tasks.output = output;
        self
    }

    /// Enable or disable completion notices for sessions without an IM binding.
    #[must_use]
    pub fn with_background_turn_notifications(mut self, enabled: bool) -> Self {
        self.background_turn_notifications = enabled;
        self
    }

    pub async fn handle_inbound(&self, envelope: InboundEnvelope) -> Result<(), EngineError> {
        if !self
            .state
            .claim_event(envelope.conversation.channel, &envelope.event_id)
            .await?
        {
            return Ok(());
        }
        let result = async {
            let topic = envelope.conversation.topic_parts();
            if let Some((parent, _)) = &topic {
                self.state
                    .save_conversation_owner(parent, &envelope.owner_id)
                    .await?;
                self.interactions
                    .owners
                    .lock()
                    .await
                    .insert(parent.clone(), envelope.owner_id.clone());
            }
            self.state
                .save_conversation_owner(&envelope.conversation, &envelope.owner_id)
                .await?;
            if envelope.direct_chat {
                let direct = topic
                    .as_ref()
                    .map_or(&envelope.conversation, |(parent, _)| parent);
                self.state.mark_direct_conversation(direct).await?;
            }
            self.interactions
                .owners
                .lock()
                .await
                .insert(envelope.conversation.clone(), envelope.owner_id.clone());
            match envelope.payload {
                InboundPayload::Text(text) => {
                    self.handle_text(
                        &envelope.conversation,
                        &envelope.owner_id,
                        &text,
                        &envelope.event_id,
                    )
                    .await
                }
                InboundPayload::TextEdited { .. } => Ok(()),
                InboundPayload::Action { token, message } => {
                    self.handle_action(
                        &envelope.conversation,
                        &envelope.owner_id,
                        &token,
                        message.as_ref(),
                    )
                    .await
                }
            }
        }
        .await;
        match result {
            Ok(()) if pending_prompts::Delivery::is_deferred() => Ok(()),
            Ok(()) => {
                self.state
                    .complete_event(envelope.conversation.channel, &envelope.event_id)
                    .await?;
                Ok(())
            }
            Err(error @ EngineError::Agent(AgentError::Uncertain(_))) => {
                self.state
                    .fence_event(envelope.conversation.channel, &envelope.event_id)
                    .await?;
                Err(error)
            }
            Err(error) => {
                if let Err(release_error) = self
                    .state
                    .release_event(envelope.conversation.channel, &envelope.event_id)
                    .await
                {
                    tracing::warn!(
                        %release_error,
                        event_id = %envelope.event_id,
                        "failed to release a retryable inbound event"
                    );
                }
                Err(error)
            }
        }
    }

    async fn handle_text(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        text: &str,
        event_id: &str,
    ) -> Result<(), EngineError> {
        let is_command = text.trim_start().starts_with('/');
        let parsed_command = is_command.then(|| self.parse_chat_input(conversation, text));
        if let Some(Ok(ParsedInput::Command(command))) = &parsed_command
            && let Some(reason) = self.unavailable_command(conversation, command).await?
        {
            return self.show_invalid_command(conversation, reason).await;
        }
        if !is_command
            && let Some(pending) = self
                .tasks
                .take_owned_issue_input(conversation, owner_id)
                .await?
        {
            return self
                .tasks
                .view(self)
                .finish_issue_input(conversation, owner_id, pending, text)
                .await;
        }
        if self
            .handle_directory_text(conversation, owner_id, text)
            .await?
        {
            return Ok(());
        }
        if !is_command
            && self
                .enqueue_switch_prompt(conversation, event_id, text)
                .await?
        {
            return Ok(());
        }
        if !is_command && let Some(pending) = self.tasks.take_input(conversation).await {
            return self
                .tasks
                .view(self)
                .finish_task_input(conversation, owner_id, pending, text)
                .await;
        }
        if !is_command && let Some(input) = self.interactions.take_session_input(conversation).await
        {
            let command = match input {
                PendingSessionInput::Rename(session)
                    if self.sessions.current(conversation).await == Some(session.clone()) =>
                {
                    SessionCommand::Rename(Some(text.trim().into()))
                }
                PendingSessionInput::Rename(_) => {
                    return Err(EngineError::InvalidInput(
                        "the attached session changed before it was renamed".into(),
                    ));
                }
            };
            return self
                .run_session_command(conversation, owner_id, command)
                .await;
        }
        if !is_command
            && let Some(interaction) = self.interactions.take_reply_mode(conversation).await
        {
            return self
                .answer_input(conversation, owner_id, &interaction, text)
                .await;
        }
        let input = match parsed_command.unwrap_or_else(|| parse_input(text)) {
            Ok(input) => input,
            Err(error) => {
                return self
                    .show_invalid_command(conversation, &error.to_string())
                    .await;
            }
        };
        if self.topic_mode(conversation)
            && matches!(
                &input,
                ParsedInput::Prompt(_)
                    | ParsedInput::Command(
                        AgentCommand::Session(_)
                            | AgentCommand::Stop
                            | AgentCommand::HistoryRecent
                            | AgentCommand::HistoryOlder
                            | AgentCommand::HistoryNewer
                            | AgentCommand::Queue
                            | AgentCommand::QueueControl(_)
                            | AgentCommand::Steer(_)
                    )
            )
            && !self.prepare_topic_input(conversation, owner_id).await?
        {
            return Ok(());
        }
        match input {
            ParsedInput::Prompt(prompt) => self.send_prompt(conversation, &prompt).await,
            ParsedInput::Command(command) => {
                self.handle_command(conversation, owner_id, command, event_id)
                    .await
            }
        }
    }

    async fn unavailable_command(
        &self,
        conversation: &ConversationRef,
        command: &AgentCommand,
    ) -> Result<Option<&'static str>, EngineError> {
        let topic_mode = self.topic_mode(conversation);
        match command {
            AgentCommand::Attach(_) | AgentCommand::Detach if topic_mode => Ok(Some(
                "Use /sessions in the main chat and reply inside the session topic.",
            )),
            AgentCommand::Sessions | AgentCommand::SessionsBackend(_)
                if topic_mode
                    && conversation.topic_parts().is_some()
                    && self
                        .sessions
                        .session_for_command_context(conversation, true)
                        .await?
                        .is_some() =>
            {
                Ok(Some("Use /sessions in the main chat to browse sessions."))
            }
            _ => Ok(None),
        }
    }

    #[allow(clippy::too_many_lines)] // Keep command dispatch aligned with the public command grammar.
    async fn handle_command(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
        command: AgentCommand,
        event_id: &str,
    ) -> Result<(), EngineError> {
        let tasks = self.tasks.view(self);
        match command {
            AgentCommand::Issues { status, milestone } => {
                tasks
                    .issue_command(
                        conversation,
                        owner_id,
                        IssueProjectIntent::List { status, milestone },
                    )
                    .await?;
            }
            AgentCommand::Issue(id) => {
                tasks
                    .show_issue(conversation, owner_id, &id, None, None, 0)
                    .await?;
            }
            AgentCommand::IssueNew(content) => {
                tasks
                    .issue_command(
                        conversation,
                        owner_id,
                        IssueProjectIntent::Create {
                            content,
                            event: event_id.into(),
                        },
                    )
                    .await?;
            }
            AgentCommand::Milestones => {
                tasks
                    .issue_command(conversation, owner_id, IssueProjectIntent::Milestones)
                    .await?;
            }
            AgentCommand::Dashboard => {
                tasks.open_dashboard(conversation, owner_id).await?;
            }
            AgentCommand::Board => {
                tasks
                    .browse_tasks(
                        conversation,
                        owner_id,
                        TaskBrowse::Board {
                            project: None,
                            page: 0,
                        },
                    )
                    .await?;
            }
            AgentCommand::Jobs => {
                tasks
                    .browse_tasks(conversation, owner_id, TaskBrowse::Jobs(0))
                    .await?;
            }
            AgentCommand::Tasks(filter) => {
                tasks
                    .show_legacy_tasks(conversation, owner_id, filter.as_deref(), 0)
                    .await?;
            }
            AgentCommand::Task(id) => {
                tasks.show_task(conversation, owner_id, &id).await?;
            }
            AgentCommand::Help => self.show_help(conversation).await?,
            AgentCommand::Sessions => {
                // Keep picker rendering out of every inbound command's stack frame.
                Box::pin(self.show_sessions(conversation, owner_id)).await?;
            }
            AgentCommand::SessionsBackend(kind) => {
                let kind = parse_backend(&kind)?;
                Box::pin(self.show_sessions_filtered(conversation, owner_id, Some(kind))).await?;
            }
            AgentCommand::Multiplexer { kind, backend } => {
                self.require_multiplexer(kind)?;
                if let Some(backend) = backend {
                    self.select_multiplexer_backend(conversation, owner_id, &backend)
                        .await?;
                } else {
                    self.show_multiplexer_root(conversation, owner_id).await?;
                }
            }
            AgentCommand::Attach(session_id) => {
                self.attach(conversation, owner_id, SessionId::new(session_id))
                    .await?;
            }
            AgentCommand::Detach => self.detach(conversation).await?,
            AgentCommand::Stop => self.stop_current(conversation).await?,
            AgentCommand::Queue => self.show_queue(conversation).await?,
            AgentCommand::QueueControl(action) => self.control_queue(conversation, &action).await?,
            AgentCommand::Steer(text) => self.steer_current(conversation, &text).await?,
            AgentCommand::Cancel => self.cancel_pending_reply(conversation, owner_id).await?,
            AgentCommand::HistoryRecent => self.show_history(conversation, None).await?,
            AgentCommand::HistoryOlder => {
                let cursor = self
                    .sessions
                    .history_cursors
                    .lock()
                    .await
                    .get(conversation)
                    .and_then(|cursors| cursors.older.clone());
                self.show_history(conversation, cursor).await?;
            }
            AgentCommand::HistoryNewer => {
                let cursor = self
                    .sessions
                    .history_cursors
                    .lock()
                    .await
                    .get(conversation)
                    .and_then(|cursors| cursors.newer.clone());
                self.show_history(conversation, cursor).await?;
            }
            AgentCommand::Session(command) => {
                self.run_session_command(conversation, owner_id, command)
                    .await?;
            }
        }
        Ok(())
    }

    /// Invalidate stale controls and rebuild bound projections after event loss.
    pub async fn recover_event_gap(&self) -> Result<(), EngineError> {
        self.interactions.actions.lock().await.clear();
        self.interactions.pending.lock().await.clear();
        self.interactions.reply_modes.lock().await.clear();
        self.interactions.session_inputs.lock().await.clear();
        self.expire_directory_drafts().await;
        for (conversation, session) in self.state.list_bindings().await? {
            if self.sessions.current(&conversation).await.as_ref() != Some(&session) {
                continue;
            }
            if let Err(error) = self.clear_session_stop_actions(&session).await {
                tracing::warn!(%error, %session, "failed to disable stale session controls");
            }
            if let Err(error) = self
                .reconcile_resumed_session(&conversation, &session)
                .await
            {
                tracing::warn!(%error, %session, "failed to recover session after event loss");
            }
        }
        Ok(())
    }

    pub async fn handle_agent_event(&self, event: AgentEvent) -> Result<(), EngineError> {
        let event = self.output.project_event(event);
        let cwd = if let Some(session) = event.session_id() {
            self.sessions
                .cache
                .lock()
                .await
                .get(&SessionId::new(session))
                .and_then(|s| s.cwd.clone())
        } else {
            None
        };
        self.tasks.record_job_message(&event, cwd.as_deref()).await;
        self.sessions.cleanup.observe(&event);
        if let AgentEvent::InteractionRequested(request) = &event
            && request.kind == InteractionKind::UserInput
        {
            return self.receive_question(request).await;
        }
        if let AgentEvent::InteractionResolved {
            session_id,
            request_id,
        } = &event
        {
            self.finish_queued_question(&InteractionKey {
                session_id: SessionId::new(session_id),
                request_id: request_id.clone(),
            })
            .await?;
        }

        self.handle_session_event(event).await
    }

    async fn handle_session_event(&self, event: AgentEvent) -> Result<(), EngineError> {
        let tasks = self.tasks.view(self);
        match &event {
            AgentEvent::SessionSwitchStarted {
                session_id,
                client_id,
            } => {
                self.handle_native_session_switch_started(session_id, client_id)
                    .await?;
                return Ok(());
            }
            AgentEvent::SessionReplaced {
                session_id,
                replacement_session_id,
                client_id,
            } => {
                return self
                    .replace_session(session_id, replacement_session_id, client_id)
                    .await;
            }
            AgentEvent::SessionSwitchFailed {
                session_id,
                client_id,
                reason,
            } => {
                return self
                    .fail_session_switch(session_id, client_id, reason)
                    .await;
            }
            AgentEvent::Connected { .. } => return Ok(()),
            AgentEvent::Disconnected { generation, .. } => {
                self.expire_directory_drafts().await;
                self.interactions
                    .actions
                    .lock()
                    .await
                    .invalidate_generation(*generation);
                self.interactions.pending.lock().await.clear();
                self.interactions.questions.lock().await.clear();
                self.interactions.reply_modes.lock().await.clear();
                self.turns.stop_actions.lock().await.clear();
                return Ok(());
            }
            AgentEvent::SessionTitleChanged { session_id, title } => {
                self.sessions
                    .set_session_title(&SessionId::new(session_id), title.clone())
                    .await;
                return Ok(());
            }
            AgentEvent::SessionStatusChanged {
                session_id,
                status: SessionStatus::Offline,
            } => {
                self.invalidate_session_actions(session_id).await?;
                return Ok(());
            }
            AgentEvent::SessionExited { session_id } => {
                tasks.task_session_event("session.end", session_id).await;
                return self.handle_session_exit(&SessionId::new(session_id)).await;
            }
            AgentEvent::SessionResumed { session_id } => {
                tasks.task_session_event("session.start", session_id).await;
                return self
                    .handle_session_resume(&SessionId::new(session_id))
                    .await;
            }
            AgentEvent::SessionAvailable { session_id } => {
                return self
                    .reconcile_available_session(&SessionId::new(session_id))
                    .await;
            }
            AgentEvent::TurnStarted {
                session_id,
                turn_id,
            } => {
                self.record_turn_started(SessionId::new(session_id), turn_id.clone())
                    .await?;
                return Ok(());
            }
            _ => {}
        }

        let Some(raw_session_id) = event.session_id() else {
            return Ok(());
        };
        let session_id = SessionId::new(raw_session_id);
        let importance = event_importance(&event);
        let Some((conversation, delivery)) = self
            .route_agent_event(&session_id, importance, &event)
            .await?
        else {
            return Ok(());
        };

        let completed = matches!(event, AgentEvent::TurnCompleted { .. });
        self.handle_routed_event(conversation.clone(), session_id, event, delivery)
            .await?;
        if completed {
            self.drain_session_switch(&conversation).await?;
        }
        Ok(())
    }

    async fn send_view(
        &self,
        conversation: &ConversationRef,
        view: &OutboundView,
    ) -> Result<MessageRef, EngineError> {
        let result = self
            .channel(conversation.channel)?
            .send(conversation, view)
            .await;
        if matches!(result, Err(crate::ChannelError::TopicsUnsupported))
            && let Some((parent, _)) = conversation.topic_parts()
        {
            self.state.record_flat_chat(&parent).await?;
        }
        result.map_err(EngineError::from)
    }

    async fn update_card_revision(
        &self,
        conversation: &ConversationRef,
        revision: &card_writes::Revision,
        view: &OutboundView,
    ) -> Result<bool, EngineError> {
        let channel = self
            .transports
            .get(&conversation.channel)
            .ok_or(EngineError::MissingChannel(conversation.channel))?;
        self.card_writes
            .update(channel.as_ref(), revision, conversation, view)
            .await
            .map_err(EngineError::from)
    }

    fn topic_mode(&self, chat: &ConversationRef) -> bool {
        self.transports
            .get(&chat.channel)
            .is_some_and(|c| c.supports_session_topics(chat))
    }

    fn parse_chat_input(
        &self,
        chat: &ConversationRef,
        text: &str,
    ) -> Result<ParsedInput, crate::InputParseError> {
        crate::command::parse_input_with_flat_session_commands(
            text,
            self.transports
                .get(&chat.channel)
                .is_some_and(|channel| channel.supports_flat_session_commands()),
        )
    }

    fn supports_flat_session_commands(&self, chat: &ConversationRef) -> bool {
        !self.topic_mode(chat)
            && self
                .transports
                .get(&chat.channel)
                .is_some_and(|channel| channel.supports_flat_session_commands())
    }

    fn channel(&self, kind: ChannelKind) -> Result<&Arc<dyn ChannelAdapter>, EngineError> {
        self.delivery_channels
            .get(&kind)
            .ok_or(EngineError::MissingChannel(kind))
    }
}

fn interaction_key(request: &InteractionRequest) -> InteractionKey {
    InteractionKey {
        session_id: SessionId::new(&request.session_id),
        request_id: match &request.rpc_id {
            Value::String(id) => id.clone(),
            id => id.to_string(),
        },
    }
}

fn event_importance(event: &AgentEvent) -> EventImportance {
    match event {
        AgentEvent::InteractionRequested(_)
        | AgentEvent::InteractionResolved { .. }
        | AgentEvent::TurnCompleted { .. } => EventImportance::Critical,
        _ => EventImportance::Stream,
    }
}

fn parse_backend(kind: &str) -> Result<crate::AgentKind, EngineError> {
    match kind {
        "antigravity" => Ok(crate::AgentKind::Antigravity),
        "claude" => Ok(crate::AgentKind::Claude),
        "opencode" => Ok(crate::AgentKind::OpenCode),
        "codex" => Ok(crate::AgentKind::Codex),
        "pi" => Ok(crate::AgentKind::Pi),
        "omp" | "oh-my-pi" => Ok(crate::AgentKind::Omp),
        _ => Err(EngineError::InvalidInput(
            "Choose codex, pi, omp, claude, opencode, or antigravity".into(),
        )),
    }
}

#[async_trait::async_trait]
impl TaskBoardUi for Engine {
    async fn clear_reply_inputs(&self, conversation: &ConversationRef) {
        self.clear_reply_inputs(conversation).await;
    }

    fn agent(&self) -> &dyn AgentAdapter {
        self.agent.as_ref()
    }
    fn sessions(&self) -> &SessionService {
        &self.sessions
    }
    async fn task_notification_recipients(
        &self,
        event: &agentix_task::TaskEvent,
    ) -> Result<Vec<(ConversationRef, Option<String>)>, EngineError> {
        let sessions = self.task_session_destinations(event).await?;
        if !sessions.is_empty() {
            return Ok(sessions);
        }
        let chats = self
            .task_notification_direct_chats(task_board::notification_actor_owner(event))
            .await?;
        Ok(chats
            .into_iter()
            .map(|(chat, owner)| (chat, Some(owner)))
            .collect())
    }
    async fn send_view(
        &self,
        conversation: &ConversationRef,
        view: &OutboundView,
    ) -> Result<MessageRef, EngineError> {
        self.channel(conversation.channel)?
            .send_sectioned(conversation, view)
            .await
            .map_err(EngineError::from)
    }
    async fn issue_action(
        &self,
        conversation: &ConversationRef,
        owner: &str,
        group: &str,
        action: UiAction,
    ) -> String {
        Engine::issue_action(self, conversation, owner, group, action).await
    }
    async fn execute_issue(
        &self,
        conversation: &ConversationRef,
        owner: &str,
        action: IssueAction,
    ) -> Result<(), EngineError> {
        self.execute_issue_round(conversation, owner, action).await
    }
    async fn update_command_menu_best_effort(
        &self,
        conversation: &ConversationRef,
        attached: bool,
    ) {
        Engine::update_command_menu_best_effort(self, conversation, attached).await;
    }
}

impl Engine {
    #[must_use]
    pub fn with_task_board(mut self, service: Arc<agentix_task::Service>) -> Self {
        self.tasks.backend = Some(service);
        self
    }

    #[must_use]
    pub fn with_task_consumer(mut self, consumer: String) -> Self {
        self.tasks.consumer = consumer;
        self
    }

    pub async fn refresh_task_board(&self) -> Result<(), EngineError> {
        self.tasks.view(self).refresh_task_board().await
    }

    pub async fn claim_task_notifications(
        &self,
        limit: u32,
    ) -> Result<Vec<crate::TaskNotification>, EngineError> {
        if self.tasks.backend.is_none() {
            return Ok(Vec::new());
        }
        Ok(self
            .state
            .claim_notifications(&self.tasks.consumer, notification_now(), 60, limit)
            .await?)
    }

    pub async fn claim_admission_notifications(
        &self,
        limit: u32,
    ) -> Result<Vec<crate::TaskNotification>, EngineError> {
        Ok(self
            .state
            .claim_notifications(
                &format!("admission:{}", self.tasks.consumer),
                notification_now(),
                60,
                limit,
            )
            .await?)
    }

    pub async fn reject_overloaded(
        &self,
        envelope: &InboundEnvelope,
        limit: usize,
    ) -> Result<bool, EngineError> {
        Ok(self
            .state
            .reject_overloaded(
                &format!("admission:{}", self.tasks.consumer),
                &envelope.conversation,
                &envelope.event_id,
                limit,
            )
            .await?)
    }

    pub async fn deliver_task_notification(
        &self,
        notification: crate::TaskNotification,
    ) -> Result<(), EngineError> {
        // The deadline is shorter than the lease, so live workers cannot overlap
        // after lease expiry. Sending and acknowledging cannot be atomic with IM.
        let result = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            if let Some(owner) = notification.owner_id.as_deref()
                && !self
                    .task_notification_owner_valid(&notification.conversation, owner)
                    .await?
            {
                tracing::debug!(
                    sequence = notification.sequence,
                    "discarding task notification with an obsolete recipient"
                );
                return Ok(());
            }
            self.send_view(&notification.conversation, &notification.view)
                .await
                .map(|_| ())
        })
        .await
        .map_err(|_| {
            EngineError::Channel(crate::ChannelError::Transport(
                "task notification timed out".into(),
            ))
        })
        .and_then(|result| result);
        let failure = result.as_ref().err().map(ToString::to_string);
        let acknowledged = self
            .state
            .finish_notification(&notification, notification_now(), failure.as_deref())
            .await?;
        tracing::debug!(target: "agentix::telemetry", sequence = notification.sequence,
            attempt = notification.attempts, acknowledged, success = result.is_ok(), "task notification delivery");
        result
    }

    async fn task_notification_owner_valid(
        &self,
        conversation: &ConversationRef,
        expected_owner: &str,
    ) -> Result<bool, EngineError> {
        let channel = self
            .transports
            .get(&conversation.channel)
            .ok_or(EngineError::MissingChannel(conversation.channel))?;
        if !channel.accepts_lifecycle_recipient(expected_owner).await {
            return Ok(false);
        }
        if let Some(owner) = self.task_conversation_owner(conversation).await? {
            return Ok(owner == expected_owner);
        }
        if let Some((parent, _)) = conversation.topic_parts() {
            let owner = self.task_conversation_owner(&parent).await?;
            return Ok(owner.as_deref() == Some(expected_owner));
        }
        // A flat legacy address can inherit a topic's owner only if the provider
        // confirms the address is a direct chat. Lookup errors remain retryable.
        let owner = self.state.first_topic_owner(conversation).await?;
        Ok(owner.as_deref() == Some(expected_owner)
            && channel
                .is_direct_chat(conversation, owner.as_deref())
                .await?)
    }

    async fn task_conversation_owner(
        &self,
        conversation: &ConversationRef,
    ) -> Result<Option<String>, EngineError> {
        if let Some(owner) = self.state.conversation_owner(conversation).await? {
            return Ok(Some(owner));
        }
        Ok(self
            .interactions
            .owners
            .lock()
            .await
            .get(conversation)
            .cloned())
    }
}

#[cfg(test)]
#[path = "engine/render_tests.rs"]
mod render_tests;

#[cfg(test)]
mod architecture_tests {
    use super::*;
    #[tokio::test]
    async fn session_service_commits_exclusive_bindings_without_engine_or_channels() {
        let state = SqliteState::in_memory().await.unwrap();
        let sessions = SessionService::new(state.clone());
        let first = ConversationRef::new(ChannelKind::Telegram, "one");
        let second = ConversationRef::new(ChannelKind::Feishu, "two");
        let pi = SessionId::new("pi:same");
        let omp = SessionId::new("omp:same");
        sessions.commit_binding(&first, &pi, false).await.unwrap();
        sessions.commit_binding(&second, &omp, false).await.unwrap();
        let moved = sessions.commit_binding(&second, &pi, true).await.unwrap();
        assert_eq!(moved.outcome.displaced_conversation, Some(first.clone()));
        assert_eq!(moved.outcome.previous_session, Some(omp.clone()));
        assert_eq!(sessions.current(&first).await, None);
        assert_eq!(sessions.current(&second).await, Some(pi.clone()));
        assert_eq!(
            state.list_bindings().await.unwrap(),
            vec![(second.clone(), pi)]
        );
        assert!(
            sessions
                .route(&omp, EventImportance::Critical)
                .await
                .is_some()
        );
        sessions.commit_detach(&second, false).await.unwrap();
        assert!(state.list_bindings().await.unwrap().is_empty());
        assert_eq!(sessions.current(&second).await, None);
    }

    #[test]
    fn history_presentation_has_no_runtime_dependency() {
        let views = presentation::history_views(
            "Pi",
            "session",
            &HistoryPage {
                turns: vec![],
                older_cursor: Some("older".into()),
                newer_cursor: None,
            },
            HistoryPresentation::History,
            crate::OutputConfig::default(),
        );
        assert_eq!(views.len(), 1);
        assert!(views[0].body.contains("No conversation history yet."));
        assert!(views[0].body.contains("/history older"));
        assert!(!views[0].body.contains("/history newer"));
    }

    #[test]
    fn antigravity_backend_can_be_selected() {
        assert_eq!(
            parse_backend("antigravity").unwrap(),
            crate::AgentKind::Antigravity
        );
    }
    #[test]
    fn claude_backend_can_be_selected() {
        assert_eq!(parse_backend("claude").unwrap(), crate::AgentKind::Claude);
    }
    #[test]
    fn multiplexer_panes_display_their_actual_backend() {
        let pane = crate::MultiplexerPane {
            id: "%1".into(),
            index: "0".into(),
            active: true,
            current_command: "pi".into(),
            cwd: "/tmp".into(),
            agent_session: Some(SessionId::new("pi:native")),
        };
        let body = presentation::multiplexer_pane_body(&pane, None, "Agent");
        assert!(body.contains("Pi"));
        assert!(!body.contains("Codex"));
    }
}
