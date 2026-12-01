use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// An opaque identifier assigned by an agent runtime.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(String);

impl SessionId {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The host's identifier, without Agentix's backend namespace.
    #[must_use]
    pub fn native_str(&self) -> &str {
        match self.0.split_once(':') {
            Some((
                "codex" | "pi" | "omp" | "oh-my-pi" | "claude" | "opencode" | "antigravity",
                native,
            )) if !native.is_empty() => native,
            _ => &self.0,
        }
    }

    #[must_use]
    pub fn task_executor(&self) -> String {
        crate::SessionKey::decode(self).map_or_else(
            || format!("agent:{self}"),
            |key| format!("agent:{}", key.agent.as_str()),
        )
    }

    #[must_use]
    pub fn matches_task_lease(&self, native: &str, executor: &str) -> bool {
        self.native_str() == native
            && crate::SessionKey::decode(self).is_none_or(|_| {
                let expected = self.task_executor();
                executor == expected || executor.starts_with(&format!("{expected}:"))
            })
    }

    #[must_use]
    pub fn short(&self) -> &str {
        let end = self.0.floor_char_boundary(8);
        &self.0[..end]
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A supported instant-messaging transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    Telegram,
    Feishu,
    Slack,
}

impl ChannelKind {
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Telegram => "Telegram",
            Self::Feishu => "Feishu",
            Self::Slack => "Slack",
        }
    }
}

impl fmt::Display for ChannelKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Telegram => "telegram",
            Self::Feishu => "feishu",
            Self::Slack => "slack",
        })
    }
}

impl FromStr for ChannelKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "telegram" => Ok(Self::Telegram),
            "feishu" => Ok(Self::Feishu),
            "slack" => Ok(Self::Slack),
            _ => Err(format!("unsupported channel kind: {value}")),
        }
    }
}

/// A chat namespace. Platform threads can be encoded in `conversation_id` by
/// their channel adapter without leaking that detail into the core.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ConversationRef {
    pub channel: ChannelKind,
    pub conversation_id: String,
}

impl ConversationRef {
    #[must_use]
    pub fn with_topic_root(&self, root: &str) -> Self {
        Self::new(self.channel, format!("{}:{root}", self.conversation_id))
    }

    #[must_use]
    pub fn topic_parts(&self) -> Option<(Self, &str)> {
        let (parent, root) = self.conversation_id.rsplit_once(':')?;
        let valid_parent = match self.channel {
            ChannelKind::Slack => parent.split_once(':').is_some(),
            ChannelKind::Feishu => !parent.contains(':'),
            ChannelKind::Telegram => {
                parent.parse::<i64>().is_ok() && root.parse::<i32>().is_ok_and(|id| id > 0)
            }
        };
        (valid_parent && !root.is_empty()).then(|| (Self::new(self.channel, parent), root))
    }

    #[must_use]
    pub fn new(channel: ChannelKind, conversation_id: impl Into<String>) -> Self {
        Self {
            channel,
            conversation_id: conversation_id.into(),
        }
    }
}

#[cfg(test)]
mod topic_tests {
    use super::*;

    #[test]
    fn topic_addresses_round_trip_platform_parent_and_root() {
        for (kind, id, root) in [
            (ChannelKind::Slack, "T:C", "root"),
            (ChannelKind::Feishu, "oc_1", "root"),
            (ChannelKind::Telegram, "-1000000012345", "31"),
        ] {
            let parent = ConversationRef::new(kind, id);
            let topic = parent.with_topic_root(root);
            assert_eq!(topic.topic_parts(), Some((parent.clone(), root)));
            assert_eq!(parent.topic_parts(), None);
        }
    }
}
