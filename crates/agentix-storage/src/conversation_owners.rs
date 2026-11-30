//! Durable destinations learned from authenticated IM input.
use agentix_domain::{ChannelKind, ConversationRef};
use sqlx::Row;

use crate::SqliteState;

impl SqliteState {
    #[cfg(any(test, feature = "test-support"))]
    pub async fn reject_owner_writes(&self, reject: bool) {
        let query = if reject {
            "CREATE TRIGGER reject_owner_insert BEFORE INSERT ON conversation_owners BEGIN SELECT RAISE(ABORT,'injected owner failure'); END"
        } else {
            "DROP TRIGGER reject_owner_insert"
        };
        sqlx::query(query).execute(&self.pool).await.unwrap();
    }

    pub async fn save_conversation_owner(
        &self,
        conversation: &ConversationRef,
        owner_id: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("INSERT INTO conversation_owners (channel, conversation_id, owner_id) VALUES (?, ?, ?) ON CONFLICT(channel, conversation_id) DO UPDATE SET owner_id = excluded.owner_id")
            .bind(conversation.channel.to_string())
            .bind(&conversation.conversation_id)
            .bind(owner_id)
            .execute(&self.pool).await?;
        Ok(())
    }

    pub async fn conversation_owner(
        &self,
        conversation: &ConversationRef,
    ) -> Result<Option<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT owner_id FROM conversation_owners WHERE channel=? AND conversation_id=?",
        )
        .bind(conversation.channel.to_string())
        .bind(&conversation.conversation_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn list_conversation_owners(
        &self,
    ) -> Result<Vec<(ConversationRef, String)>, sqlx::Error> {
        let rows = sqlx::query("SELECT channel, conversation_id, owner_id FROM conversation_owners ORDER BY channel, conversation_id")
            .fetch_all(&self.pool).await?;
        rows.into_iter()
            .map(|row| {
                let channel = row
                    .get::<String, _>("channel")
                    .parse::<ChannelKind>()
                    .map_err(|message| {
                        sqlx::Error::Decode(Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            message,
                        )))
                    })?;
                Ok((
                    ConversationRef::new(channel, row.get::<String, _>("conversation_id")),
                    row.get("owner_id"),
                ))
            })
            .collect()
    }

    /// Legacy private chats may have an owner stored only on a topic address.
    pub async fn first_topic_owner(
        &self,
        parent: &ConversationRef,
    ) -> Result<Option<String>, sqlx::Error> {
        if parent.channel == ChannelKind::Telegram || parent.topic_parts().is_some() {
            return Ok(None);
        }
        let prefix = format!("{}:", parent.conversation_id);
        // The exclusive upper bound increments the last byte of the colon prefix.
        let end = format!("{};", parent.conversation_id);
        sqlx::query_scalar(
            "SELECT owner_id FROM conversation_owners
             WHERE channel = ?1 AND conversation_id > ?2 AND conversation_id < ?3
             AND instr(substr(conversation_id, length(?2) + 1), ':') = 0
             ORDER BY conversation_id LIMIT 1",
        )
        .bind(parent.channel.to_string())
        .bind(prefix)
        .bind(end)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn mark_direct_conversation(
        &self,
        conversation: &ConversationRef,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO direct_conversations (channel, conversation_id) VALUES (?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(conversation.channel.to_string())
        .bind(&conversation.conversation_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_direct_conversations(&self) -> Result<Vec<ConversationRef>, sqlx::Error> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT channel, conversation_id FROM direct_conversations")
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|(kind, id)| {
                let channel = kind.parse::<ChannelKind>().map_err(|error| {
                    sqlx::Error::Decode(Box::new(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        error,
                    )))
                })?;
                Ok(ConversationRef::new(channel, id))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn owners_are_updated_per_conversation_and_cleared_only_for_changed_bots() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.sqlite3");
        let state = SqliteState::open(&path).await.unwrap();
        state
            .reconcile_channel_identity(ChannelKind::Feishu, "bot-a")
            .await
            .unwrap();
        state
            .reconcile_channel_identity(ChannelKind::Telegram, "bot-t")
            .await
            .unwrap();
        let feishu = ConversationRef::new(ChannelKind::Feishu, "same-chat");
        let telegram = ConversationRef::new(ChannelKind::Telegram, "same-chat");
        state
            .save_conversation_owner(&feishu, "old-owner")
            .await
            .unwrap();
        state.mark_direct_conversation(&feishu).await.unwrap();
        state
            .save_conversation_owner(&feishu, "new-owner")
            .await
            .unwrap();
        state
            .save_conversation_owner(&telegram, "telegram-owner")
            .await
            .unwrap();
        drop(state);
        let state = SqliteState::open(&path).await.unwrap();
        let owners = state.list_conversation_owners().await.unwrap();
        assert_eq!(owners.len(), 2);
        assert!(owners.contains(&(feishu.clone(), "new-owner".into())));
        assert_eq!(
            state.list_direct_conversations().await.unwrap(),
            vec![feishu]
        );
        state
            .reconcile_channel_identity(ChannelKind::Feishu, "bot-a")
            .await
            .unwrap();
        assert_eq!(state.list_conversation_owners().await.unwrap(), owners);
        state
            .reconcile_channel_identity(ChannelKind::Feishu, "bot-b")
            .await
            .unwrap();
        assert_eq!(
            state.list_conversation_owners().await.unwrap(),
            vec![(telegram, "telegram-owner".into())]
        );
        assert!(state.list_direct_conversations().await.unwrap().is_empty());
    }
}
