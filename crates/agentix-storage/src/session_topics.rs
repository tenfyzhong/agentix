//! Durable IM topic roots, independent of live session bindings.
use crate::SqliteState;
use agentix_domain::{ConversationRef, SessionId};

impl SqliteState {
    pub async fn record_flat_chat(&self, parent: &ConversationRef) -> Result<(), sqlx::Error> {
        sqlx::query("INSERT OR IGNORE INTO flat_chats(channel,chat) VALUES (?,?)")
            .bind(parent.channel.to_string())
            .bind(&parent.conversation_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn flat_chats(
        &self,
        channel: agentix_domain::ChannelKind,
    ) -> Result<Vec<ConversationRef>, sqlx::Error> {
        let chats: Vec<String> = sqlx::query_scalar("SELECT chat FROM flat_chats WHERE channel=?")
            .bind(channel.to_string())
            .fetch_all(&self.pool)
            .await?;
        Ok(chats
            .into_iter()
            .map(|chat| ConversationRef::new(channel, chat))
            .collect())
    }

    /// A persisted receipt fences an unknown remote result, including a process exit after sending.
    pub async fn claim_topic_root(
        &self,
        parent: &ConversationRef,
        session: &SessionId,
        receipt: &str,
    ) -> Result<String, sqlx::Error> {
        sqlx::query_scalar("INSERT INTO pending_topic_roots(channel,chat,session,receipt) VALUES(?,?,?,?) ON CONFLICT(channel,chat,session) DO UPDATE SET receipt=pending_topic_roots.receipt RETURNING receipt")
            .bind(parent.channel.to_string()).bind(&parent.conversation_id).bind(session.as_str()).bind(receipt).fetch_one(&self.pool).await
    }

    pub async fn release_topic_root(
        &self,
        parent: &ConversationRef,
        session: &SessionId,
        receipt: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM pending_topic_roots WHERE channel=? AND chat=? AND session=? AND receipt=?")
            .bind(parent.channel.to_string()).bind(&parent.conversation_id).bind(session.as_str()).bind(receipt).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn update_topic_lifecycle(
        &self,
        session: &SessionId,
        exited: bool,
    ) -> Result<Vec<(ConversationRef, String)>, sqlx::Error> {
        let rows: Vec<(String,String,String)> = sqlx::query_as("UPDATE session_topics SET exited=? WHERE session=? AND exited!=? RETURNING channel,chat,root")
            .bind(exited).bind(session.as_str()).bind(exited).fetch_all(&self.pool).await?;
        rows.into_iter()
            .map(|(channel, chat, root)| {
                let kind = channel.parse().map_err(sqlx::Error::Protocol)?;
                Ok((ConversationRef::new(kind, chat), root))
            })
            .collect()
    }

    pub async fn topic_exited(
        &self,
        parent: &ConversationRef,
        root: &str,
    ) -> Result<bool, sqlx::Error> {
        Ok(sqlx::query_scalar(
            "SELECT exited FROM session_topics WHERE channel=? AND chat=? AND root=?",
        )
        .bind(parent.channel.to_string())
        .bind(&parent.conversation_id)
        .bind(root)
        .fetch_optional(&self.pool)
        .await?
        .unwrap_or(false))
    }

    pub async fn topics_for_channel(
        &self,
        channel: agentix_domain::ChannelKind,
    ) -> Result<Vec<(ConversationRef, SessionId)>, sqlx::Error> {
        let rows: Vec<(String, String, String)> =
            sqlx::query_as("SELECT chat,root,session FROM session_topics WHERE channel=?")
                .bind(channel.to_string())
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(chat, root, session)| {
                (
                    ConversationRef::new(channel, chat).with_topic_root(&root),
                    SessionId::new(session),
                )
            })
            .collect())
    }

    pub async fn session_topic(
        &self,
        parent: &ConversationRef,
        session: &SessionId,
    ) -> Result<Option<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT root FROM session_topics WHERE channel=? AND chat=? AND session=?",
        )
        .bind(parent.channel.to_string())
        .bind(&parent.conversation_id)
        .bind(session.as_str())
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn topic_session(
        &self,
        parent: &ConversationRef,
        root: &str,
    ) -> Result<Option<SessionId>, sqlx::Error> {
        let session: Option<String> = sqlx::query_scalar(
            "SELECT session FROM session_topics WHERE channel=? AND chat=? AND root=?",
        )
        .bind(parent.channel.to_string())
        .bind(&parent.conversation_id)
        .bind(root)
        .fetch_optional(&self.pool)
        .await?;
        Ok(session.map(SessionId::new))
    }

    /// Return the canonical root even when a concurrent caller won the insert.
    pub async fn save_session_topic(
        &self,
        parent: &ConversationRef,
        session: &SessionId,
        root: &str,
    ) -> Result<String, sqlx::Error> {
        sqlx::query_scalar("INSERT INTO session_topics(channel,chat,session,root) VALUES (?,?,?,?) ON CONFLICT(channel,chat,session) DO UPDATE SET root=session_topics.root RETURNING root")
            .bind(parent.channel.to_string()).bind(&parent.conversation_id).bind(session.as_str()).bind(root).fetch_one(&self.pool).await
    }
}

#[cfg(test)]
mod tests {
    use crate::SqliteState;
    use agentix_domain::{ChannelKind, ConversationRef, SessionId};

    #[tokio::test]
    async fn session_topics_survive_restart_and_are_scoped_to_chat_and_bot() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.sqlite3");
        let session = SessionId::new("codex:session-a");
        let chat = ConversationRef::new(ChannelKind::Slack, "T:C");
        let other = ConversationRef::new(ChannelKind::Slack, "T:D");
        let state = SqliteState::open(&path).await.unwrap();
        state
            .reconcile_channel_identity(chat.channel, "bot")
            .await
            .unwrap();
        assert_eq!(
            state
                .save_session_topic(&chat, &session, "1.0")
                .await
                .unwrap(),
            "1.0"
        );
        assert_eq!(
            state
                .save_session_topic(&chat, &session, "2.0")
                .await
                .unwrap(),
            "1.0"
        );
        assert_eq!(state.session_topic(&other, &session).await.unwrap(), None);
        state.record_flat_chat(&chat).await.unwrap();
        drop(state);
        let state = SqliteState::open(&path).await.unwrap();
        assert_eq!(
            state.flat_chats(chat.channel).await.unwrap(),
            vec![chat.clone()]
        );
        assert_eq!(
            state.topic_session(&chat, "1.0").await.unwrap(),
            Some(session.clone())
        );
        state
            .reconcile_channel_identity(chat.channel, "other-bot")
            .await
            .unwrap();
        assert_eq!(state.session_topic(&chat, &session).await.unwrap(), None);
        assert_eq!(state.flat_chats(chat.channel).await.unwrap(), Vec::new());
    }
}
