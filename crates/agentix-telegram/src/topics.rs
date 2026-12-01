use std::collections::{HashMap, HashSet};

use agentix_domain::{ChannelError, ChannelKind, ConversationRef};
use serde::{Deserialize, Serialize};
use teloxide::prelude::{ChatId, Message};
use teloxide::requests::Payload;
use teloxide::types::{Chat, ChatKind, ChatPublic, MessageId, PublicChatKind, ThreadId, True};

#[derive(Default)]
pub(super) struct Topics {
    pub(super) bot: Option<BotInfo>,
    forums: HashMap<ChatId, bool>,
    sessions: HashSet<(ChatId, ThreadId)>,
}

// teloxide's GetMe response predates private chat topics.
#[derive(Serialize)]
pub(super) struct GetBotInfo {}

impl Payload for GetBotInfo {
    type Output = BotInfo;
    const NAME: &'static str = "GetMe";
}

// Bot API 10.5 added setMySettings after the pinned teloxide release.
#[derive(Serialize)]
pub(super) struct SetPrivateTopicMode {
    pub(super) has_topics_enabled: bool,
}

impl Payload for SetPrivateTopicMode {
    type Output = True;
    const NAME: &'static str = "SetMySettings";
}

#[derive(Deserialize)]
pub(super) struct BotInfo {
    pub(super) id: u64,
    pub(super) username: String,
    #[serde(default)]
    pub(super) has_topics_enabled: bool,
}

impl Topics {
    pub(super) fn observe(&mut self, chat: &Chat) {
        if let ChatKind::Public(ChatPublic {
            kind: PublicChatKind::Supergroup(group),
            ..
        }) = &chat.kind
        {
            self.forums.insert(chat.id, group.is_forum);
        }
    }

    pub(super) fn register(&mut self, topic: &ConversationRef) {
        let Ok((chat, Some(thread))) = parse_address(topic) else {
            return;
        };
        if chat.0 < 0 {
            // Restored topics identify forums until an inbound update refreshes the chat type.
            self.forums.entry(chat).or_insert(true);
        }
        self.sessions.insert((chat, thread));
    }

    pub(super) fn enabled(&self, chat: ChatId) -> bool {
        if chat.0 > 0 {
            self.bot.as_ref().is_some_and(|bot| bot.has_topics_enabled)
        } else {
            self.forums.get(&chat) == Some(&true)
        }
    }

    pub(super) fn inbound_address(&self, message: &Message) -> Option<ConversationRef> {
        let parent = ConversationRef::new(ChannelKind::Telegram, message.chat.id.to_string());
        let Some(thread) = forum_thread(message) else {
            return Some(parent);
        };
        // Private users can open the picker from a topic Telegram created for their first message.
        (self.enabled(message.chat.id)
            && (message.chat.is_private() || self.sessions.contains(&(message.chat.id, thread))))
        .then(|| parent.with_topic_root(&thread.0.0.to_string()))
    }
}

pub(super) fn forum_thread(message: &Message) -> Option<ThreadId> {
    // A reply in an ordinary chat can also carry a thread ID. General is the parent.
    message
        .thread_id
        .filter(|ThreadId(MessageId(id))| message.is_topic_message && *id > 1)
}

pub(super) fn parse_address(
    conversation: &ConversationRef,
) -> Result<(ChatId, Option<ThreadId>), ChannelError> {
    if conversation.channel != ChannelKind::Telegram {
        return Err(ChannelError::InvalidPayload(
            "Telegram adapter received a non-Telegram conversation".into(),
        ));
    }
    let topic = conversation.topic_parts();
    let parent = topic.as_ref().map_or(conversation, |(parent, _)| parent);
    let chat = parent
        .conversation_id
        .parse::<i64>()
        .map(ChatId)
        .map_err(|error| ChannelError::InvalidPayload(error.to_string()))?;
    let thread = topic
        .map(|(_, root)| root.parse::<i32>().map(|id| ThreadId(MessageId(id))))
        .transpose()
        .map_err(|error| ChannelError::InvalidPayload(error.to_string()))?;
    Ok((chat, thread))
}

pub(super) fn topic_name(title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        return "Session".into();
    }
    title.chars().take(128).collect()
}
