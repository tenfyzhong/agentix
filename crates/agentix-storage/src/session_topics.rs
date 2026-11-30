//! Durable IM topic roots, independent of live session bindings.
use crate::SqliteState;
use agentix_domain::{ConversationRef, SessionId};

impl SqliteState {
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
        drop(state);
        let state = SqliteState::open(&path).await.unwrap();
        assert_eq!(
            state.topic_session(&chat, "1.0").await.unwrap(),
            Some(session.clone())
        );
        state
            .reconcile_channel_identity(chat.channel, "other-bot")
            .await
            .unwrap();
        assert_eq!(state.session_topic(&chat, &session).await.unwrap(), None);
    }
}
