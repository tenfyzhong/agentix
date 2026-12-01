//! Telegram long-polling channel adapter.

mod rate_limit;
mod topics;

use rate_limit::RateLimiter;
use topics::{GetBotInfo, SetPrivateTopicMode, Topics, forum_thread, parse_address, topic_name};

use std::collections::HashSet;
use std::sync::{Arc, RwLock};
use std::time::Duration;

pub use agentix_domain::include_reply_context;
use agentix_domain::{
    ActionButton, ChannelAdapter, ChannelError, ChannelKind, CommandMenu, ConversationRef,
    InboundEnvelope, MessageCenter, MessageRef, OutboundView, ViewStatus,
};
use async_trait::async_trait;
use telegram_markdown_v2::{UnsupportedTagsStrategy, convert_with_strategy};
use teloxide::prelude::*;
use teloxide::requests::{HasPayload, JsonRequest, Output, Request};
use teloxide::sugar::request::RequestLinkPreviewExt;
use teloxide::types::{
    BotCommand, BotCommandScope, InlineKeyboardButton, InlineKeyboardMarkup, MenuButton, MessageId,
    ParseMode, ThreadId,
};

const BASE_MENU_COMMANDS: [(&str, &str); 4] = [
    ("sessions", "Browse running sessions"),
    ("cancel", "Cancel pending input"),
    ("rmux", "Manage rmux workspaces"),
    ("help", "Show available commands"),
];
const ATTACHED_COMMAND_MARKER: &str = "✌️ ";
use tokio::sync::{Mutex, OnceCell, mpsc};
use tokio_util::sync::CancellationToken;

const TELEGRAM_TEXT_LIMIT: usize = 4_096;

#[derive(Debug, Clone)]
pub struct TelegramPolicy {
    owner_user_ids: Arc<RwLock<HashSet<u64>>>,
}

impl TelegramPolicy {
    #[must_use]
    pub fn new(owner_user_ids: impl IntoIterator<Item = u64>) -> Self {
        Self {
            owner_user_ids: Arc::new(RwLock::new(owner_user_ids.into_iter().collect())),
        }
    }

    #[must_use]
    pub fn is_owner(&self, user_id: u64) -> bool {
        self.owner_user_ids
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&user_id)
    }

    fn add_owner(&self, user_id: u64) {
        self.owner_user_ids
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(user_id);
    }

    #[must_use]
    pub fn accept_text(
        &self,
        user_id: u64,
        private_chat: bool,
        text: &str,
        bot_username: &str,
    ) -> Option<String> {
        if !self.is_owner(user_id) {
            return None;
        }
        if private_chat {
            return Some(text.trim().to_owned());
        }
        let mention = format!("@{bot_username}");
        if !text
            .to_ascii_lowercase()
            .contains(&mention.to_ascii_lowercase())
        {
            return None;
        }
        Some(
            strip_ascii_case_insensitive(text, &mention)
                .trim()
                .to_owned(),
        )
    }
}

#[async_trait]
pub trait TelegramOwnerClaimer: Send + Sync {
    async fn claim(&self, code: &str, owner_user_id: u64) -> Result<bool, String>;
}

#[derive(Clone)]
struct OwnerClaim {
    claimer: Arc<dyn TelegramOwnerClaimer>,
    completed: Arc<Mutex<bool>>,
}

impl OwnerClaim {
    async fn claim(&self, code: &str, owner_user_id: u64) -> Option<Result<bool, String>> {
        let mut completed = self.completed.lock().await;
        if *completed {
            return None;
        }
        let result = self.claimer.claim(code, owner_user_id).await;
        if matches!(result, Ok(true)) {
            *completed = true;
        }
        Some(result)
    }
}

fn replied_text(message: &Message) -> Option<&str> {
    message
        .quote()
        .map(|quote| quote.text.as_str())
        .filter(|text| !text.trim().is_empty())
        .or_else(|| {
            message
                .reply_to_message()
                .and_then(|reply| reply.text().or_else(|| reply.caption()))
        })
}

#[derive(Clone)]
pub struct TelegramAdapter {
    bot: Bot,
    topics: Arc<RwLock<Topics>>,
    threaded_mode: Option<bool>,
    applied_settings: Arc<OnceCell<()>>,
    policy: TelegramPolicy,
    owner_claim: Option<OwnerClaim>,
    rate_limiter: Arc<RateLimiter>,
    messages: MessageCenter,
    menu_commands: Vec<BotCommand>,
}

impl TelegramAdapter {
    #[must_use]
    pub fn new(token: impl Into<String>, owner_user_ids: impl IntoIterator<Item = u64>) -> Self {
        Self::with_bot(Bot::new(token.into()), TelegramPolicy::new(owner_user_ids))
    }

    #[must_use]
    pub fn with_bot(bot: Bot, policy: TelegramPolicy) -> Self {
        Self {
            bot,
            topics: Arc::default(),
            threaded_mode: None,
            applied_settings: Arc::default(),
            policy,
            owner_claim: None,
            rate_limiter: Arc::new(RateLimiter::default()),
            messages: MessageCenter::default(),
            menu_commands: menu_commands(),
        }
    }

    /// Set the bot's private chat topic mode when activating the connection.
    #[must_use]
    pub fn with_threaded_mode(mut self, enabled: bool) -> Self {
        self.threaded_mode = Some(enabled);
        self.applied_settings = Arc::default();
        self
    }

    /// Configure the default menu registered when polling starts.
    #[must_use]
    pub fn with_menu_commands(mut self, commands: Vec<BotCommand>) -> Self {
        self.menu_commands = commands;
        self
    }

    #[must_use]
    pub fn with_owner_claimer(mut self, claimer: Arc<dyn TelegramOwnerClaimer>) -> Self {
        self.owner_claim = Some(OwnerClaim {
            claimer,
            completed: Arc::new(Mutex::new(false)),
        });
        self
    }

    /// Bot API operations share rate limits and preserve order within each chat.
    async fn request<R>(
        &self,
        request: R,
        method: &str,
        chat: Option<ChatId>,
    ) -> Result<Output<R>, teloxide::RequestError>
    where
        R: Request<Err = teloxide::RequestError>,
    {
        let conversation =
            chat.map(|chat| ConversationRef::new(ChannelKind::Telegram, chat.0.to_string()));
        self.messages
            .outbound(
                conversation.as_ref(),
                self.rate_limiter.send(request, method, chat),
            )
            .await
    }

    /// Registers the supported commands and selects the commands menu button.
    pub async fn register_menu(&self) -> Result<(), ChannelError> {
        self.request(
            self.bot.set_my_commands(self.menu_commands.clone()),
            "setMyCommands",
            None,
        )
        .await
        .map_err(|error| ChannelError::Transport(error.to_string()))?;
        self.request(
            self.bot
                .set_chat_menu_button()
                .menu_button(MenuButton::Commands),
            "setChatMenuButton",
            None,
        )
        .await
        .map_err(|error| ChannelError::Transport(error.to_string()))?;
        Ok(())
    }
    fn inbound_address(&self, message: &Message) -> Option<ConversationRef> {
        let mut topics = self
            .topics
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        topics.observe(&message.chat);
        topics.inbound_address(message)
    }

    fn accept_message_text(
        &self,
        message: &Message,
        user_id: u64,
        text: &str,
        username: &str,
        conversation: &ConversationRef,
    ) -> Option<String> {
        self.policy
            .accept_text(user_id, message.chat.is_private(), text, username)
            .or_else(|| {
                (conversation.topic_parts().is_some() && self.policy.is_owner(user_id))
                    .then(|| text.trim().to_owned())
            })
    }

    async fn bot_info(&self, threaded_mode: Option<bool>) -> Result<(u64, String), ChannelError> {
        let mut info = self
            .request(
                JsonRequest::new(self.bot.clone(), GetBotInfo {}),
                "getMe",
                None,
            )
            .await
            .map_err(|_| {
                ChannelError::Transport("Telegram getMe failed while resolving bot identity".into())
            })?;
        if let Some(enabled) = threaded_mode.filter(|enabled| *enabled != info.has_topics_enabled) {
            let request = self.request(
                JsonRequest::new(
                    self.bot.clone(),
                    SetPrivateTopicMode {
                        has_topics_enabled: enabled,
                    },
                ),
                "setMySettings",
                None,
            );
            if tokio::time::timeout(Duration::from_secs(5), request)
                .await
                .is_ok_and(|result| result.is_ok())
            {
                info.has_topics_enabled = enabled;
            } else {
                tracing::warn!(
                    requested = enabled,
                    "Telegram setMySettings failed; continuing with the reported private topic mode"
                );
            }
        }
        let identity = (info.id, info.username.clone());
        self.topics
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .bot = Some(info);
        Ok(identity)
    }

    async fn forward_message(
        &self,
        message: &Message,
        username: &str,
        inbound: &mpsc::Sender<InboundEnvelope>,
    ) -> Result<(), teloxide::RequestError> {
        let Some(user) = message.from.as_ref() else {
            return Ok::<(), teloxide::RequestError>(());
        };
        let Some(text) = message.text() else {
            return Ok(());
        };
        if let Some(code) = parse_claim_command(text) {
            handle_owner_claim(self, message, user.id.0, code).await;
            return Ok(());
        }
        let Some(conversation) = self.inbound_address(message) else {
            return Ok(());
        };
        let Some(text) =
            self.accept_message_text(message, user.id.0, text, username, &conversation)
        else {
            return Ok(());
        };
        let text = include_reply_context(&text, replied_text(message));
        let envelope = InboundEnvelope::text(
            format!("{}:{}", message.chat.id.0, message.id.0),
            conversation,
            user.id.0.to_string(),
            text,
        )
        .with_direct_chat(message.chat.is_private());
        if self.messages.inbound(inbound, envelope).await.is_err() {
            tracing::warn!("Telegram inbound queue is closed");
        }
        Ok(())
    }

    fn edited_messages(
        &self,
        inbound: mpsc::Sender<InboundEnvelope>,
        username: String,
    ) -> teloxide::dispatching::UpdateHandler<teloxide::RequestError> {
        let edit_adapter = self.clone();
        let edit_inbound = inbound;
        let edit_username = username;
        Update::filter_edited_message().endpoint(move |message: Message, update: Update| {
            let adapter = edit_adapter.clone();
            let inbound = edit_inbound.clone();
            let username = edit_username.clone();
            async move {
                if let (Some(user), Some(text)) = (message.from.as_ref(), message.text())
                    && let Some(conversation) = adapter.inbound_address(&message)
                    && let Some(text) = adapter.accept_message_text(
                        &message,
                        user.id.0,
                        text,
                        &username,
                        &conversation,
                    )
                {
                    let original = format!("{}:{}", message.chat.id.0, message.id.0);
                    let envelope = InboundEnvelope {
                        event_id: format!("{original}:edit:{}", update.id.0),
                        conversation,
                        owner_id: user.id.0.to_string(),
                        direct_chat: message.chat.is_private(),
                        payload: agentix_domain::InboundPayload::TextEdited {
                            original_event_id: original,
                            version: i64::from(update.id.0),
                            text,
                        },
                    };
                    if adapter.messages.inbound(&inbound, envelope).await.is_err() {
                        tracing::warn!("Telegram inbound queue is closed");
                    }
                }
                Ok::<(), teloxide::RequestError>(())
            }
        })
    }

    async fn initialize_bot(&self) -> Result<String, ChannelError> {
        let started = std::time::Instant::now();
        self.apply_connection_settings().await;
        let (_, username) = self.bot_info(None).await?;
        self.register_menu().await?;
        tracing::info!(
            elapsed_ms = started.elapsed().as_millis(),
            "Telegram initialization completed; starting update polling"
        );
        Ok(username)
    }
}

#[async_trait]
impl ChannelAdapter for TelegramAdapter {
    async fn apply_connection_settings(&self) {
        if self.threaded_mode.is_some() {
            let _ = self
                .applied_settings
                .get_or_try_init(|| async { self.bot_info(self.threaded_mode).await.map(|_| ()) })
                .await;
        }
    }

    fn supports_session_topics(&self, conversation: &ConversationRef) -> bool {
        parse_chat_id(conversation).is_ok_and(|chat| {
            self.topics
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .enabled(chat)
        })
    }

    async fn register_session_topic(&self, topic: &ConversationRef) {
        self.topics
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .register(topic);
    }

    async fn create_session_topic(
        &self,
        parent: &ConversationRef,
        view: &OutboundView,
    ) -> Result<String, ChannelError> {
        let chat_id = parse_chat_id(parent)?;
        let topic = self
            .request(
                self.bot
                    .create_forum_topic(chat_id, topic_name(&view.title)),
                "createForumTopic",
                Some(chat_id),
            )
            .await
            .map_err(|error| delivery_error(&error))?;
        Ok(topic.thread_id.0.0.to_string())
    }

    async fn update_session_topic_root(
        &self,
        parent: &ConversationRef,
        root: &str,
        view: &OutboundView,
    ) -> Result<(), ChannelError> {
        let (chat_id, Some(thread)) = parse_address(&parent.with_topic_root(root))? else {
            return Err(ChannelError::InvalidPayload(
                "Telegram topic ID is missing".into(),
            ));
        };
        let request = self
            .bot
            .edit_forum_topic(chat_id, thread)
            .name(topic_name(&view.title));
        match self.request(request, "editForumTopic", Some(chat_id)).await {
            Ok(_) => Ok(()),
            Err(teloxide::RequestError::Api(teloxide::ApiError::Unknown(ref error)))
                if matches!(
                    error.as_str(),
                    "Bad Request: TOPIC_NOT_MODIFIED" | "Bad Request: topic not modified"
                ) =>
            {
                Ok(())
            }
            Err(error) => Err(delivery_error(&error)),
        }
    }

    fn topic_root_title_matches(&self, rendered: &str, expected: &str) -> bool {
        topic_name(rendered) == topic_name(expected)
    }

    async fn topic_link(&self, topic: &ConversationRef) -> Result<Option<String>, ChannelError> {
        let (chat, Some(ThreadId(MessageId(thread)))) = parse_address(topic)? else {
            return Ok(None);
        };
        let link = if chat.0 > 0 {
            let topics = self
                .topics
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            topics
                .bot
                .as_ref()
                .map(|bot| format!("https://t.me/{}/{thread}", bot.username))
        } else {
            (-1_000_000_000_000_i64)
                .checked_sub(chat.0)
                .filter(|group| *group > 0)
                .map(|group| format!("https://t.me/c/{group}/{thread}"))
        };
        Ok(link)
    }

    async fn replace_owners(&self, owners: &[String]) {
        *self
            .policy
            .owner_user_ids
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = owners
            .iter()
            .filter_map(|owner| owner.parse::<u64>().ok())
            .collect();
    }

    async fn accepts_lifecycle_recipient(&self, owner_id: &str) -> bool {
        owner_id
            .parse::<u64>()
            .is_ok_and(|id| self.policy.is_owner(id))
    }

    async fn is_direct_chat(
        &self,
        conversation: &ConversationRef,
        owner_id: Option<&str>,
    ) -> Result<bool, ChannelError> {
        let Ok(ChatId(chat_id)) = parse_chat_id(conversation) else {
            return Ok(false);
        };
        Ok(chat_id > 0
            && u64::try_from(chat_id).is_ok_and(|id| self.policy.is_owner(id))
            && owner_id.is_none_or(|owner| owner.parse::<i64>() == Ok(chat_id)))
    }

    async fn identity(&self) -> Result<Option<String>, ChannelError> {
        let (id, _) = self.bot_info(None).await?;
        Ok(Some(id.to_string()))
    }

    fn streaming_update_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(5)
    }

    fn kind(&self) -> ChannelKind {
        ChannelKind::Telegram
    }

    async fn run(
        &self,
        inbound: mpsc::Sender<InboundEnvelope>,
        shutdown: CancellationToken,
    ) -> Result<(), ChannelError> {
        let username = self.initialize_bot().await?;

        let message_adapter = self.clone();
        let message_inbound = inbound.clone();
        let message_username = username.clone();
        let message_handler = Update::filter_message().endpoint(move |message: Message| {
            let adapter = message_adapter.clone();
            let inbound = message_inbound.clone();
            let username = message_username.clone();
            async move { adapter.forward_message(&message, &username, &inbound).await }
        });

        let edit_handler = self.edited_messages(inbound.clone(), username.clone());

        let callback_adapter = self.clone();
        let callback_policy = self.policy.clone();
        let callback_inbound = inbound;
        let callback_handler =
            Update::filter_callback_query().endpoint(move |bot: Bot, query: CallbackQuery| {
                let adapter = callback_adapter.clone();
                let policy = callback_policy.clone();
                let inbound = callback_inbound.clone();
                async move {
                    let acknowledgement = adapter.request(
                        bot.answer_callback_query(query.id.clone()),
                        "answerCallbackQuery",
                        None,
                    );
                    let delivery = async {
                        if !policy.is_owner(query.from.id.0) {
                            return;
                        }
                        let (Some(token), Some(message)) =
                            (query.data.as_deref(), query.regular_message())
                        else {
                            return;
                        };
                        let Some(conversation) = adapter.inbound_address(message) else {
                            return;
                        };
                        let envelope = InboundEnvelope::action_from_message(
                            query.id.0.clone(),
                            conversation.clone(),
                            query.from.id.0.to_string(),
                            token,
                            MessageRef::new(conversation, message.id.0.to_string()),
                        )
                        .with_direct_chat(message.chat.is_private());
                        if adapter.messages.inbound(&inbound, envelope).await.is_err() {
                            tracing::warn!("Telegram inbound queue is closed");
                        }
                    };
                    // A throttled acknowledgement must not block the inbound side.
                    let (result, ()) = tokio::join!(acknowledgement, delivery);
                    result.map(|_| ())
                }
            });

        let handler = dptree::entry()
            .branch(message_handler)
            .branch(edit_handler)
            .branch(callback_handler);
        let mut dispatcher = Dispatcher::builder(self.bot.clone(), handler).build();
        let shutdown_token = dispatcher.shutdown_token();
        tokio::spawn(async move {
            shutdown.cancelled().await;
            let _ = shutdown_token.shutdown();
        });
        dispatcher.dispatch().await;
        Ok(())
    }

    async fn send(
        &self,
        conversation: &ConversationRef,
        view: &OutboundView,
    ) -> Result<MessageRef, ChannelError> {
        let guard = agentix_metrics::global().start(agentix_metrics::Operation::TelegramSend);
        let result = async {
            let (chat_id, thread_id) = parse_address(conversation)?;
            let mut request = self
                .bot
                .send_message(chat_id, render_text(view))
                .parse_mode(ParseMode::MarkdownV2)
                .disable_link_preview(true);
            request.payload_mut().message_thread_id = thread_id;
            if let Some(keyboard) = render_keyboard(&view.actions) {
                request = request.reply_markup(keyboard);
            }
            let message = self
                .request(request, "sendMessage", Some(chat_id))
                .await
                .map_err(|error| delivery_error(&error))?;
            Ok(MessageRef::new(
                conversation.clone(),
                message.id.0.to_string(),
            ))
        }
        .await;
        guard.result(&result);
        result
    }

    async fn send_sectioned(
        &self,
        conversation: &ConversationRef,
        view: &OutboundView,
    ) -> Result<MessageRef, ChannelError> {
        let mut last = None;
        for message in sectioned_messages(view) {
            last = Some(self.send(conversation, &message).await?);
        }
        last.ok_or_else(|| ChannelError::InvalidPayload("Empty sectioned response".into()))
    }

    async fn update(
        &self,
        conversation: &ConversationRef,
        message: &MessageRef,
        view: &OutboundView,
    ) -> Result<(), ChannelError> {
        agentix_metrics::global()
            .track(agentix_metrics::Operation::TelegramUpdate, async {
                let chat_id = parse_chat_id(conversation)?;
                let message_id = message
                    .message_id
                    .parse::<i32>()
                    .map(MessageId)
                    .map_err(|error| ChannelError::InvalidPayload(error.to_string()))?;
                let request = self
                    .bot
                    .edit_message_text(chat_id, message_id, render_text(view))
                    .parse_mode(ParseMode::MarkdownV2)
                    .disable_link_preview(true);
                let keyboard = render_keyboard(&view.actions).unwrap_or_else(|| {
                    InlineKeyboardMarkup::new(Vec::<Vec<InlineKeyboardButton>>::new())
                });
                match self
                    .request(
                        request.reply_markup(keyboard),
                        "editMessageText",
                        Some(chat_id),
                    )
                    .await
                {
                    Ok(_)
                    | Err(teloxide::RequestError::Api(teloxide::ApiError::MessageNotModified)) => {
                        Ok(())
                    }
                    Err(error) => Err(delivery_error(&error)),
                }
            })
            .await
    }

    async fn delete_message(&self, message: &MessageRef) -> Result<(), ChannelError> {
        let chat_id = parse_chat_id(&message.conversation)?;
        let message_id = message
            .message_id
            .parse::<i32>()
            .map(MessageId)
            .map_err(|error| ChannelError::InvalidPayload(error.to_string()))?;
        match self
            .request(
                self.bot.delete_message(chat_id, message_id),
                "deleteMessage",
                Some(chat_id),
            )
            .await
        {
            Ok(_)
            | Err(teloxide::RequestError::Api(teloxide::ApiError::MessageToDeleteNotFound)) => {
                Ok(())
            }
            Err(error) => Err(delivery_error(&error)),
        }
    }

    async fn disable_actions(&self, message: &MessageRef) -> Result<(), ChannelError> {
        let chat_id = parse_chat_id(&message.conversation)?;
        let message_id = message
            .message_id
            .parse::<i32>()
            .map(MessageId)
            .map_err(|error| ChannelError::InvalidPayload(error.to_string()))?;
        self.request(
            self.bot
                .edit_message_reply_markup(chat_id, message_id)
                .reply_markup(InlineKeyboardMarkup::new(
                    Vec::<Vec<InlineKeyboardButton>>::new(),
                )),
            "editMessageReplyMarkup",
            Some(chat_id),
        )
        .await
        .map_err(|error| delivery_error(&error))?;
        Ok(())
    }

    fn supports_command_menu_sync(&self) -> bool {
        true
    }

    async fn sync_command_menu(
        &self,
        conversation: &ConversationRef,
        menu: &CommandMenu,
    ) -> Result<(), ChannelError> {
        self.set_command_menu(conversation, menu).await
    }

    async fn set_command_menu(
        &self,
        conversation: &ConversationRef,
        menu: &CommandMenu,
    ) -> Result<(), ChannelError> {
        let chat_id = parse_chat_id(conversation)?;
        let mut commands = menu
            .commands
            .iter()
            .map(|command| {
                let description = if command.contextual {
                    format!("{ATTACHED_COMMAND_MARKER}{}", command.description)
                } else {
                    command.description.clone()
                };
                BotCommand::new(&command.name, description)
            })
            .collect::<Vec<_>>();
        // Telegram shares this menu with General and the other topics in the chat.
        if conversation.topic_parts().is_some()
            && !commands.iter().any(|command| command.command == "sessions")
            && let Some(sessions) = self
                .menu_commands
                .iter()
                .find(|command| command.command == "sessions")
        {
            commands.insert(0, sessions.clone());
        }
        self.request(
            self.bot
                .set_my_commands(commands)
                .scope(BotCommandScope::Chat {
                    chat_id: chat_id.into(),
                }),
            "setMyCommands",
            Some(chat_id),
        )
        .await
        .map_err(|error| ChannelError::Transport(error.to_string()))?;
        Ok(())
    }
}

async fn handle_owner_claim(
    adapter: &TelegramAdapter,
    message: &Message,
    owner_user_id: u64,
    code: &str,
) {
    if !message.chat.is_private() {
        return;
    }
    let Some(claim) = adapter.owner_claim.as_ref() else {
        return;
    };
    let Some(result) = claim.claim(code, owner_user_id).await else {
        return;
    };
    match result {
        Ok(true) => {
            adapter.policy.add_owner(owner_user_id);
            send_claim_response(
                adapter,
                message,
                "Owner claimed. This Telegram account can now use Agentix.",
            )
            .await;
        }
        Ok(false) => {
            send_claim_response(
                adapter,
                message,
                "The claim code is invalid or expired. Generate a new code in the local Agentix terminal.",
            )
            .await;
        }
        Err(error) => {
            tracing::error!(%error, "failed to persist claimed Telegram owner");
            send_claim_response(
                adapter,
                message,
                "Owner claim failed. Check the Agentix server logs and try again.",
            )
            .await;
        }
    }
}

fn parse_claim_command(input: &str) -> Option<&str> {
    let mut words = input.split_whitespace();
    let raw_command = words.next()?;
    let command = raw_command
        .split_once('@')
        .map_or(raw_command, |(name, _)| name);
    if command != "/claim" {
        return None;
    }
    let code = words.next()?;
    words.next().is_none().then_some(code)
}

async fn send_claim_response(adapter: &TelegramAdapter, message: &Message, text: &str) {
    let chat_id = message.chat.id;
    let mut request = adapter.bot.send_message(chat_id, text);
    request.payload_mut().message_thread_id = forum_thread(message);
    if let Err(error) = adapter.request(request, "sendMessage", Some(chat_id)).await {
        tracing::warn!(%error, "failed to send Telegram owner claim response");
    }
}

#[must_use]
pub fn menu_commands() -> Vec<BotCommand> {
    menu_commands_for(agentix_domain::MultiplexerKind::default())
}

#[must_use]
pub fn menu_commands_for(
    kind: impl Into<Option<agentix_domain::MultiplexerKind>>,
) -> Vec<BotCommand> {
    let kind = kind.into();
    let mut commands: Vec<_> = BASE_MENU_COMMANDS
        .into_iter()
        .filter_map(|(command, description)| {
            if command == "rmux" {
                kind.map(|kind| BotCommand::new(kind.as_str(), "Manage terminal workspaces"))
            } else {
                Some(BotCommand::new(command, description))
            }
        })
        .collect();
    commands.sort_by(|left, right| left.command.cmp(&right.command));
    commands
}

#[must_use]
pub fn attached_menu_commands() -> Vec<BotCommand> {
    let mut commands: Vec<_> = [
        ("sessions", "Browse running sessions"),
        ("rmux", "Manage rmux workspaces"),
        ("current", "Show the attached session"),
        ("history", "Show recent conversation history"),
        ("queue", "Show queued follow-up messages"),
        ("stop", "Stop the active turn"),
        ("detach", "Detach the current session"),
        ("compact", "Compact the session context"),
        ("fork", "Fork and attach a copy"),
        ("fast", "Toggle Fast mode"),
        ("clear", "Start a fresh session"),
        ("exit", "Detach the session"),
        ("diff", "Show Git changes"),
        ("rename", "Rename the session"),
        ("model", "Show or change the model"),
        ("reasoning", "Show or change reasoning effort"),
        ("skills", "List available skills"),
        ("plan", "Enter plan mode"),
        ("goal", "Show or manage the goal"),
        ("review", "Review uncommitted changes"),
        ("status", "Show detailed session status"),
        ("mcp", "Show MCP server status"),
        ("cancel", "Cancel pending input"),
        ("help", "Show available commands"),
    ]
    .into_iter()
    .map(|(command, description)| {
        let is_base_command = BASE_MENU_COMMANDS
            .iter()
            .any(|(base_command, _)| base_command == &command);
        let description = if is_base_command {
            description.to_owned()
        } else {
            format!("{ATTACHED_COMMAND_MARKER}{description}")
        };
        BotCommand::new(command, description)
    })
    .collect();
    commands.sort_by(|left, right| {
        let rank = |command: &BotCommand| {
            !BASE_MENU_COMMANDS
                .iter()
                .any(|(name, _)| *name == command.command)
        };
        rank(left)
            .cmp(&rank(right))
            .then_with(|| left.command.cmp(&right.command))
    });
    commands
}

/// Task-board messages are independent: each description carries only its own controls.
fn sectioned_messages(view: &OutboundView) -> Vec<OutboundView> {
    if view.sections.is_empty() {
        return vec![view.clone()];
    }
    let mut messages = Vec::new();
    let mut placed = HashSet::new();
    for section in &view.sections {
        let body = if section.title.is_empty() {
            section.body.clone()
        } else {
            format!("**{}**\n{}", section.title, section.body)
        };
        let mut message = OutboundView::text(&view.title, body);
        message.subtitle.clone_from(&view.subtitle);
        message.status = view.status;
        for token in &section.action_tokens {
            if let Some(action) = view.actions.iter().find(|action| &action.token == token)
                && !action.disabled
                && placed.insert(token.clone())
            {
                message.actions.push(colored_action(action));
            }
        }
        if !message.body.trim().is_empty() || !message.actions.is_empty() {
            messages.push(message);
        }
    }
    let remaining: Vec<_> = view
        .actions
        .iter()
        .filter(|action| !action.disabled && !placed.contains(&action.token))
        .map(colored_action)
        .collect();
    if !remaining.is_empty() {
        let mut footer = OutboundView::text(&view.title, "Choose an action.");
        footer.actions = remaining;
        messages.push(footer);
    }
    if messages.is_empty() {
        messages.push(view.clone());
    }
    messages
}

fn colored_action(action: &ActionButton) -> ActionButton {
    let mut action = action.clone();
    let prefix = match action.style {
        agentix_domain::ActionStyle::Primary => "🔵 ",
        agentix_domain::ActionStyle::Danger => "🔴 ",
        agentix_domain::ActionStyle::Default => "",
    };
    action.label = format!("{prefix}{}", action.label);
    action
}

#[must_use]
pub fn render_text(view: &OutboundView) -> String {
    let mut header = if view.status == ViewStatus::Background {
        format!("⚫ Background\n{}", view.title)
    } else {
        view.title.clone()
    };
    if let Some(subtitle) = &view.subtitle {
        header.push('\n');
        header.push_str(subtitle);
    }
    let header = render_plain_text_with_limit(&header, TELEGRAM_TEXT_LIMIT);
    if view.body.is_empty() || header.len() + 2 >= TELEGRAM_TEXT_LIMIT {
        return header;
    }

    let body_limit = TELEGRAM_TEXT_LIMIT - header.len() - 2;
    format!(
        "{header}\n\n{}",
        render_markdown_with_limit(&view.body, body_limit)
    )
}

#[must_use]
pub fn render_keyboard(actions: &[ActionButton]) -> Option<InlineKeyboardMarkup> {
    let actions: Vec<_> = actions.iter().filter(|action| !action.disabled).collect();
    if actions.is_empty() {
        return None;
    }
    let rows = actions
        .chunks(2)
        .map(|actions| {
            actions
                .iter()
                .map(|action| {
                    if let Some(url) = action
                        .url
                        .as_deref()
                        .and_then(|url| url::Url::parse(url).ok())
                    {
                        InlineKeyboardButton::url(action.label.clone(), url)
                    } else {
                        InlineKeyboardButton::callback(action.label.clone(), action.token.clone())
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    Some(InlineKeyboardMarkup::new(rows))
}

fn parse_chat_id(conversation: &ConversationRef) -> Result<ChatId, ChannelError> {
    parse_address(conversation).map(|(chat, _)| chat)
}

fn render_plain_text_with_limit(text: &str, max_bytes: usize) -> String {
    render_with_limit(text, max_bytes, |value| {
        teloxide::utils::markdown::escape(value)
    })
}

fn render_markdown_with_limit(text: &str, max_bytes: usize) -> String {
    render_with_limit(text, max_bytes, |value| {
        convert_markdown_with_blockquotes(value).map_or_else(
            |error| {
                tracing::warn!(%error, "failed to convert agent Markdown for Telegram");
                teloxide::utils::markdown::escape(value)
            },
            |rendered| rendered.trim_end_matches('\n').to_owned(),
        )
    })
}

fn convert_markdown_with_blockquotes(text: &str) -> telegram_markdown_v2::Result<String> {
    let mut chunks = Vec::new();
    let mut quoted = None;
    let mut lines = Vec::new();
    let mut fence: Option<MarkdownFence> = None;

    for line in text.lines() {
        let quote_content = line
            .strip_prefix('>')
            .map(|content| content.strip_prefix(' ').unwrap_or(content));
        let line_quoted = fence.map_or_else(|| quote_content.is_some(), |fence| fence.quoted);
        let content = if line_quoted {
            quote_content.unwrap_or(line)
        } else {
            line
        };
        if quoted.is_some_and(|current| current != line_quoted) {
            render_markdown_chunk(&mut chunks, quoted.unwrap_or(false), &lines)?;
            lines.clear();
        }
        quoted = Some(line_quoted);
        lines.push(content.to_owned());

        if let Some(marker) = markdown_fence_marker(content) {
            match fence {
                None => {
                    fence = Some(MarkdownFence {
                        marker: marker.marker,
                        length: marker.length,
                        quoted: line_quoted,
                    });
                }
                Some(open)
                    if marker.closing
                        && marker.marker == open.marker
                        && marker.length >= open.length =>
                {
                    fence = None;
                }
                Some(_) => {}
            }
        }
    }
    render_markdown_chunk(&mut chunks, quoted.unwrap_or(false), &lines)?;
    Ok(chunks.join("\n\n"))
}

fn render_markdown_chunk(
    chunks: &mut Vec<String>,
    quoted: bool,
    lines: &[String],
) -> telegram_markdown_v2::Result<()> {
    let source = lines.join("\n");
    let source = source.trim_matches('\n');
    if source.trim().is_empty() {
        return Ok(());
    }
    let rendered = convert_with_strategy(source, UnsupportedTagsStrategy::Escape)?;
    let rendered = rendered.trim_end_matches('\n');
    if quoted {
        let rendered = escape_nested_blockquotes(rendered);
        chunks.push(
            rendered
                .lines()
                .map(|line| {
                    if line.is_empty() {
                        ">".to_owned()
                    } else {
                        format!("> {line}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
    } else {
        chunks.push(rendered.to_owned());
    }
    Ok(())
}

fn escape_nested_blockquotes(text: &str) -> String {
    let mut inside_preformatted = false;
    text.split('\n')
        .map(|line| {
            let fence_boundary = line.starts_with("```");
            let rendered = if inside_preformatted {
                line.to_owned()
            } else {
                escape_blockquote_prefix(line)
            };
            if fence_boundary {
                inside_preformatted = !inside_preformatted;
            }
            rendered
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_blockquote_prefix(line: &str) -> String {
    let mut rest = line;
    let mut escaped = String::new();
    while let Some(after_marker) = rest.strip_prefix('>') {
        escaped.push_str("\\>");
        rest = after_marker;
        if let Some(after_space) = rest.strip_prefix(' ') {
            escaped.push(' ');
            rest = after_space;
        }
    }
    if escaped.is_empty() {
        line.to_owned()
    } else {
        escaped.push_str(rest);
        escaped
    }
}

#[derive(Clone, Copy)]
struct MarkdownFence {
    marker: u8,
    length: usize,
    quoted: bool,
}

struct MarkdownFenceMarker {
    marker: u8,
    length: usize,
    closing: bool,
}

fn markdown_fence_marker(line: &str) -> Option<MarkdownFenceMarker> {
    let indentation = line.bytes().take_while(|byte| *byte == b' ').count();
    if indentation > 3 {
        return None;
    }
    let line = &line[indentation..];
    let marker = *line.as_bytes().first()?;
    if marker != b'`' && marker != b'~' {
        return None;
    }
    let length = line.bytes().take_while(|byte| *byte == marker).count();
    if length < 3 {
        return None;
    }
    Some(MarkdownFenceMarker {
        marker,
        length,
        closing: line[length..].trim().is_empty(),
    })
}

fn render_with_limit<F>(text: &str, max_bytes: usize, render: F) -> String
where
    F: Fn(&str) -> String,
{
    let rendered = render(text);
    if rendered.len() <= max_bytes {
        return rendered;
    }

    let suffix = "…";
    if max_bytes < suffix.len() {
        return String::new();
    }
    let mut end = text.floor_char_boundary(text.len().min(max_bytes - suffix.len()));
    loop {
        let candidate = format!("{}{suffix}", &text[..end]);
        let rendered = render(&candidate);
        if rendered.len() <= max_bytes {
            return rendered;
        }
        let overflow = rendered.len() - max_bytes;
        let next_end = end.saturating_sub(overflow.max(1));
        end = text.floor_char_boundary(next_end);
    }
}

fn strip_ascii_case_insensitive(text: &str, needle: &str) -> String {
    let mut result = text.to_owned();
    loop {
        let lowercase = result.to_ascii_lowercase();
        let needle = needle.to_ascii_lowercase();
        let Some(position) = lowercase.find(&needle) else {
            return result;
        };
        result.replace_range(position..position + needle.len(), "");
    }
}

fn delivery_error(error: &teloxide::RequestError) -> ChannelError {
    match error {
        teloxide::RequestError::Api(_) | teloxide::RequestError::MigrateToChatId(_) => {
            ChannelError::Rejected(error.to_string())
        }
        teloxide::RequestError::RetryAfter(_) => ChannelError::NotSent(error.to_string()),
        _ => ChannelError::Transport(error.to_string()),
    }
}

#[cfg(test)]
mod reload_tests {
    use super::*;
    #[tokio::test]
    async fn owner_reload_updates_existing_connection_clones() {
        let adapter = TelegramAdapter::new("mock", [1]);
        let live = adapter.clone();
        adapter.replace_owners(&["2".into()]).await;
        assert!(live.policy.is_owner(2));
        assert!(!live.policy.is_owner(1));
    }
}

#[cfg(test)]
mod sectioned_tests {
    use super::*;

    #[test]
    fn section_messages_preserve_controls_once_and_skip_unknown_or_disabled_tokens() {
        let mut view = OutboundView::text("Tasks", "Fallback");
        for (token, disabled) in [("a", false), ("disabled", true), ("unplaced", false)] {
            view.actions.push(ActionButton {
                url: None,
                disabled,
                label: token.into(),
                token: token.into(),
                style: agentix_domain::ActionStyle::Danger,
            });
        }
        for title in ["First", "Second"] {
            view.sections.push(agentix_domain::ViewSection {
                title: title.into(),
                body: "Description".into(),
                action_tokens: vec!["a".into(), "unknown".into(), "disabled".into()],
                ..Default::default()
            });
        }
        let messages = sectioned_messages(&view);
        let tokens: Vec<_> = messages
            .iter()
            .flat_map(|m| &m.actions)
            .map(|a| a.token.as_str())
            .collect();
        assert_eq!(tokens, ["a", "unplaced"]);
        assert!(messages[0].body.contains("First"));
        assert_eq!(messages[0].actions[0].label, "🔴 a");
        assert!(messages[1].actions.is_empty());
        assert_eq!(messages.last().unwrap().actions[0].token, "unplaced");
    }
}
