use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{ChannelKind, ConversationRef};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelCommand {
    pub name: String,
    pub description: String,
    pub contextual: bool,
}

impl ChannelCommand {
    #[must_use]
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            contextual: false,
        }
    }

    #[must_use]
    pub fn contextual(mut self) -> Self {
        self.contextual = true;
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandMenu {
    pub commands: Vec<ChannelCommand>,
}

impl CommandMenu {
    #[must_use]
    pub fn new(commands: Vec<ChannelCommand>) -> Self {
        Self { commands }
    }
}

/// Adds an earlier IM message as model-visible context for a normal prompt.
#[must_use]
pub fn include_reply_context(input: &str, quoted: Option<&str>) -> String {
    if input.trim_start().starts_with('/') {
        return input.to_owned();
    }
    let Some(quoted) = quoted.map(str::trim).filter(|quoted| !quoted.is_empty()) else {
        return input.to_owned();
    };
    let quoted = quoted
        .lines()
        .map(|line| {
            if line.is_empty() {
                ">".to_owned()
            } else {
                format!("> {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("**Quoted message**\n\n{quoted}\n\n{input}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InboundPayload {
    Text(String),
    TextEdited {
        original_event_id: String,
        version: i64,
        text: String,
    },
    Action {
        token: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<MessageRef>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboundEnvelope {
    pub event_id: String,
    pub conversation: ConversationRef,
    pub owner_id: String,
    /// True when the authenticated event arrived in a private chat with this bot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct_chat: bool,
    pub payload: InboundPayload,
}

impl InboundEnvelope {
    #[must_use]
    pub fn text(
        event_id: impl Into<String>,
        conversation: ConversationRef,
        owner_id: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            event_id: event_id.into(),
            conversation,
            owner_id: owner_id.into(),
            direct_chat: false,
            payload: InboundPayload::Text(text.into()),
        }
    }

    #[must_use]
    pub fn action(
        event_id: impl Into<String>,
        conversation: ConversationRef,
        owner_id: impl Into<String>,
        token: impl Into<String>,
    ) -> Self {
        Self {
            event_id: event_id.into(),
            conversation,
            owner_id: owner_id.into(),
            direct_chat: false,
            payload: InboundPayload::Action {
                token: token.into(),
                message: None,
            },
        }
    }

    #[must_use]
    pub fn action_from_message(
        event_id: impl Into<String>,
        conversation: ConversationRef,
        owner_id: impl Into<String>,
        token: impl Into<String>,
        message: MessageRef,
    ) -> Self {
        Self {
            event_id: event_id.into(),
            conversation,
            owner_id: owner_id.into(),
            direct_chat: false,
            payload: InboundPayload::Action {
                token: token.into(),
                message: Some(message),
            },
        }
    }

    #[must_use]
    pub fn with_direct_chat(mut self, direct_chat: bool) -> Self {
        self.direct_chat = direct_chat;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewStatus {
    Info,
    Running,
    Waiting,
    Success,
    Warning,
    Error,
    Muted,
    Background,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStyle {
    Primary,
    Default,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionButton {
    /// A native navigation target. URL buttons do not submit their placement token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    pub label: String,
    pub token: String,
    pub style: ActionStyle,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewSection {
    /// Actions from `OutboundView::actions` placed after this section by rich renderers.
    /// Flat renderers retain the complete action list as a fallback.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_tokens: Vec<String>,
    pub title: String,
    pub body: String,
    pub collapsible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expanded: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboundView {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<ViewSection>,
    pub title: String,
    pub subtitle: Option<String>,
    pub body: String,
    pub status: ViewStatus,
    pub actions: Vec<ActionButton>,
}

impl OutboundView {
    /// Recover a root created by a previous version of Agentix from its card body.
    #[must_use]
    pub fn from_session_topic_root(title: &str, body: &str) -> Option<Self> {
        let body = body.trim();
        if matches!(body, "Session exited" | "Session resumed") {
            return Some(Self::text(title, body));
        }
        let mut lines = body.lines().map(str::trim).filter(|line| !line.is_empty());
        let header = lines.next()?;
        let session = header.strip_prefix("Session ")?;
        let id = session
            .strip_suffix(" · Reply in this topic to continue.")
            .unwrap_or(session);
        let reference = lines.next()?;
        let receipt = reference.strip_prefix("Topic reference: ")?;
        if id.is_empty()
            || id.len() > 8
            || uuid::Uuid::parse_str(receipt).is_err()
            || lines.next().is_some()
        {
            return None;
        }
        Some(Self::text(title, format!("{header}\n\n{reference}")))
    }

    #[must_use]
    pub fn text(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            sections: Vec::new(),
            title: title.into(),
            subtitle: None,
            body: body.into(),
            status: ViewStatus::Info,
            actions: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MessageRef {
    pub conversation: ConversationRef,
    pub message_id: String,
}

impl MessageRef {
    #[must_use]
    pub fn new(conversation: ConversationRef, message_id: impl Into<String>) -> Self {
        Self {
            conversation,
            message_id: message_id.into(),
        }
    }
}

#[derive(Debug, Error)]
pub enum ChannelError {
    /// No remote commit is possible; local admission expired or failed.
    #[error("channel operation was not sent: {0}")]
    NotSent(String),
    /// Remote mutation outcome may be unknown, including malformed responses.
    #[error("channel transport failed: {0}")]
    Transport(String),
    /// The provider explicitly rejected the operation without committing it.
    #[error("channel rejected the message: {0}")]
    Rejected(String),
    #[error("this chat does not support thread replies")]
    TopicsUnsupported,
    /// Local validation failed before dispatch; never use for invalid responses.
    #[error("channel payload is invalid: {0}")]
    InvalidPayload(String),
}

#[async_trait]
pub trait ChannelAdapter: Send + Sync {
    /// Some providers support both threaded and flat chats.
    fn supports_session_topics(&self, _chat: &ConversationRef) -> bool {
        false
    }

    /// Whether session bindings in this chat must address a topic.
    fn requires_session_topics(&self, _chat: &ConversationRef) -> bool {
        false
    }

    /// Whether the channel offers typed commands for managing flat-chat bindings.
    fn supports_flat_session_commands(&self) -> bool {
        true
    }

    fn register_flat_chat(&self, _parent: &ConversationRef) {}

    async fn topic_link(&self, _topic: &ConversationRef) -> Result<Option<String>, ChannelError> {
        Ok(None)
    }

    /// Create the channel's topic anchor and return its durable identifier.
    async fn create_session_topic(
        &self,
        parent: &ConversationRef,
        view: &OutboundView,
    ) -> Result<String, ChannelError> {
        self.send(parent, view)
            .await
            .map(|message| message.message_id)
    }

    async fn update_session_topic_root(
        &self,
        parent: &ConversationRef,
        root: &str,
        view: &OutboundView,
    ) -> Result<(), ChannelError> {
        self.update(parent, &MessageRef::new(parent.clone(), root), view)
            .await
    }

    /// Read an existing Agentix-authored session root. Foreign messages are never returned.
    async fn existing_topic_root(
        &self,
        _parent: &ConversationRef,
        _root: &str,
    ) -> Result<Option<OutboundView>, ChannelError> {
        Ok(None)
    }

    /// Compare a title read from the channel with the expected title as rendered by it.
    fn topic_root_title_matches(&self, rendered: &str, expected: &str) -> bool {
        rendered == expected
    }

    /// Search this bot's recent top-level messages after an ambiguous creation result.
    async fn recover_topic_root(
        &self,
        _parent: &ConversationRef,
        _receipt: &str,
    ) -> Result<Option<String>, ChannelError> {
        Ok(None)
    }

    /// Admit owner replies without a mention in a known session topic.
    async fn register_session_topic(&self, _topic: &ConversationRef) {}

    /// Validate replacement credentials without starting another event consumer.
    async fn prepare_connection(&self) -> Result<(), ChannelError> {
        self.identity().await.map(|_| ())
    }

    /// Apply provider settings when the service activates this connection.
    async fn apply_connection_settings(&self) -> Result<(), ChannelError> {
        Ok(())
    }

    /// Replace the authorization policy shared by existing receive callbacks.
    /// Owners have already been validated by the service configuration loader.
    async fn replace_owners(&self, _owners: &[String]) {}

    /// Check whether an observed direct chat's owner is still authorized.
    async fn accepts_lifecycle_recipient(&self, _owner_id: &str) -> bool {
        true
    }

    /// Identify a legacy destination whose direct-chat status was not recorded.
    async fn is_direct_chat(
        &self,
        _conversation: &ConversationRef,
        _owner_id: Option<&str>,
    ) -> Result<bool, ChannelError> {
        Ok(false)
    }

    /// Minimum interval for non-terminal stream and working-duration updates.
    fn streaming_update_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(1)
    }

    fn kind(&self) -> ChannelKind;

    /// Stable, non-secret bot identity. Credential rotation must not change it.
    /// Resolve before restoring durable routes. None is for identity-free adapters.
    async fn identity(&self) -> Result<Option<String>, ChannelError> {
        Ok(None)
    }

    async fn run(
        &self,
        _inbound: mpsc::Sender<InboundEnvelope>,
        _shutdown: CancellationToken,
    ) -> Result<(), ChannelError> {
        Ok(())
    }

    async fn send(
        &self,
        conversation: &ConversationRef,
        view: &OutboundView,
    ) -> Result<MessageRef, ChannelError>;

    /// Send a browse response with controls after their associated descriptions.
    /// Flat channels may emit independent messages and return the final message;
    /// callers must not treat this reference as an editable aggregate.
    async fn send_sectioned(
        &self,
        conversation: &ConversationRef,
        view: &OutboundView,
    ) -> Result<MessageRef, ChannelError> {
        self.send(conversation, view).await
    }

    async fn update(
        &self,
        conversation: &ConversationRef,
        message: &MessageRef,
        view: &OutboundView,
    ) -> Result<(), ChannelError>;

    /// Delete a bot-owned message. Success must mean it no longer exists;
    /// deleting an already absent message is successful too.
    async fn delete_message(&self, _message: &MessageRef) -> Result<(), ChannelError> {
        Err(ChannelError::Rejected(
            "message deletion is unsupported".into(),
        ))
    }

    async fn disable_actions(&self, _message: &MessageRef) -> Result<(), ChannelError> {
        Ok(())
    }

    /// Whether native command metadata needs synchronization. Adapters overriding
    /// `sync_command_menu` must opt in so callers can skip unused menu discovery.
    fn supports_command_menu_sync(&self) -> bool {
        false
    }

    /// Synchronizes native command metadata without sending chat messages.
    /// Channels that present menus as messages may leave this as a no-op.
    async fn sync_command_menu(
        &self,
        _conversation: &ConversationRef,
        _menu: &CommandMenu,
    ) -> Result<(), ChannelError> {
        Ok(())
    }

    /// Presents or updates the command menu, potentially sending a chat message.
    async fn set_command_menu(
        &self,
        _conversation: &ConversationRef,
        _menu: &CommandMenu,
    ) -> Result<(), ChannelError> {
        Ok(())
    }
}

/// Persists an owner after validating a one-time bootstrap code. String-based
/// channel adapters share this boundary; platform IDs remain opaque to the core.
#[async_trait]
pub trait OwnerClaimer: Send + Sync {
    async fn claim(&self, code: &str, owner_id: &str) -> Result<bool, String>;
}
