//! Durable IM topic roots, independent of live session bindings.
use crate::SqliteState;
use agentix_domain::{ConversationRef, SessionId};
use sqlx::Row;

/// A persisted topic root and the last message contents acknowledged by the channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSessionTopic {
    pub parent: ConversationRef,
    pub root: String,
    pub exited: bool,
    pub rendered_title: Option<String>,
    pub rendered_body: Option<String>,
}

impl SqliteState {
    pub(crate) async fn migrate_session_topics(&self) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS session_topics (
                channel TEXT NOT NULL,
                chat TEXT NOT NULL,
                session TEXT NOT NULL,
                root TEXT NOT NULL,
                exited INTEGER NOT NULL DEFAULT 0,
                rendered_title TEXT,
                rendered_body TEXT,
                PRIMARY KEY(channel,chat,session),
                UNIQUE(channel,chat,root)
            )",
        )
        .execute(&mut *tx)
        .await?;
        let columns =
            sqlx::query_scalar::<_, String>("SELECT name FROM pragma_table_info('session_topics')")
                .fetch_all(&mut *tx)
                .await?;
        for column in ["rendered_title", "rendered_body"] {
            if !columns.iter().any(|name| name == column) {
                sqlx::query(&format!(
                    "ALTER TABLE session_topics ADD COLUMN {column} TEXT"
                ))
                .execute(&mut *tx)
                .await?;
            }
        }
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS session_topics_by_session ON session_topics(session)",
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }

    /// Whether this exact session is known to local IM routing, including offline bindings.
    pub async fn has_saved_session_route(&self, session: &SessionId) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM session_topics WHERE session=?1
                UNION ALL SELECT 1 FROM bindings WHERE session_id=?1
            )",
        )
        .bind(session.as_str())
        .fetch_one(&self.pool)
        .await
    }

    pub async fn session_topics_for_session(
        &self,
        session: &SessionId,
    ) -> Result<Vec<StoredSessionTopic>, sqlx::Error> {
        let rows = sqlx::query(
            "SELECT channel,chat,root,exited,rendered_title,rendered_body
             FROM session_topics WHERE session=?",
        )
        .bind(session.as_str())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let channel = row
                    .try_get::<&str, _>("channel")?
                    .parse()
                    .map_err(sqlx::Error::Protocol)?;
                Ok(StoredSessionTopic {
                    parent: ConversationRef::new(channel, row.try_get::<String, _>("chat")?),
                    root: row.try_get("root")?,
                    exited: row.try_get("exited")?,
                    rendered_title: row.try_get("rendered_title")?,
                    rendered_body: row.try_get("rendered_body")?,
                })
            })
            .collect()
    }

    /// Record a successful write only while the same session and lifecycle own the root.
    pub async fn mark_topic_rendered(
        &self,
        topic: &StoredSessionTopic,
        session: &SessionId,
        title: &str,
        body: &str,
    ) -> Result<bool, sqlx::Error> {
        let updated = sqlx::query(
            "UPDATE session_topics SET rendered_title=?,rendered_body=?
             WHERE channel=? AND chat=? AND root=? AND session=? AND exited=?",
        )
        .bind(title)
        .bind(body)
        .bind(topic.parent.channel.to_string())
        .bind(&topic.parent.conversation_id)
        .bind(&topic.root)
        .bind(session.as_str())
        .bind(topic.exited)
        .execute(&self.pool)
        .await?;
        Ok(updated.rows_affected() == 1)
    }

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
        Ok(self
            .topic_routes_with_lifecycle(channel)
            .await?
            .into_iter()
            .map(|(topic, session, _)| (topic, session))
            .collect())
    }

    /// Saved topic routes and their last confirmed exit state.
    pub async fn topic_routes_with_lifecycle(
        &self,
        channel: agentix_domain::ChannelKind,
    ) -> Result<Vec<(ConversationRef, SessionId, bool)>, sqlx::Error> {
        let rows: Vec<(String, String, String, bool)> =
            sqlx::query_as("SELECT chat,root,session,exited FROM session_topics WHERE channel=?")
                .bind(channel.to_string())
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(chat, root, session, exited)| {
                (
                    ConversationRef::new(channel, chat).with_topic_root(&root),
                    SessionId::new(session),
                    exited,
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
    async fn legacy_topic_render_metadata_starts_unknown_and_keeps_the_root() {
        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("legacy-state.sqlite3");
        let pool = SqlitePoolOptions::new()
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(true),
            )
            .await
            .unwrap();
        sqlx::query("CREATE TABLE session_topics (channel TEXT NOT NULL, chat TEXT NOT NULL, session TEXT NOT NULL, root TEXT NOT NULL, exited INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(channel,chat,session), UNIQUE(channel,chat,root))")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO session_topics(channel,chat,session,root,exited) VALUES ('feishu','oc_room','codex:legacy','om_root',1)")
            .execute(&pool).await.unwrap();
        pool.close().await;

        let state = SqliteState::open(&path).await.unwrap();
        let session = SessionId::new("codex:legacy");
        let mut topics = state.session_topics_for_session(&session).await.unwrap();
        let topic = topics.pop().unwrap();
        assert!(topics.is_empty());
        assert_eq!(
            topic.parent,
            ConversationRef::new(ChannelKind::Feishu, "oc_room")
        );
        assert_eq!(topic.root, "om_root");
        assert!(topic.exited);
        assert_eq!(
            (
                topic.rendered_title.as_deref(),
                topic.rendered_body.as_deref()
            ),
            (None, None)
        );

        assert!(
            state
                .mark_topic_rendered(&topic, &session, "Actual title", "Session exited")
                .await
                .unwrap()
        );
        state.pool.close().await;
        let reopened = SqliteState::open(&path).await.unwrap();
        let confirmed = reopened
            .session_topics_for_session(&session)
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(confirmed.root, topic.root);
        assert!(confirmed.exited);
        assert_eq!(confirmed.rendered_title.as_deref(), Some("Actual title"));
        assert_eq!(confirmed.rendered_body.as_deref(), Some("Session exited"));
    }

    #[tokio::test]
    async fn rendered_topic_write_is_fenced_by_root_chat_channel_session_and_lifecycle() {
        let state = SqliteState::in_memory().await.unwrap();
        let session = SessionId::new("codex:shared");
        let different_session = SessionId::new("codex:other");
        let chat = ConversationRef::new(ChannelKind::Slack, "T:C");
        let different_chat = ConversationRef::new(ChannelKind::Slack, "T:D");
        let different_channel = ConversationRef::new(ChannelKind::Feishu, "T:C");
        for parent in [&chat, &different_chat, &different_channel] {
            state
                .save_session_topic(parent, &session, "root")
                .await
                .unwrap();
        }
        state
            .save_session_topic(&chat, &different_session, "other-root")
            .await
            .unwrap();
        let mut topic = state
            .session_topics_for_session(&session)
            .await
            .unwrap()
            .into_iter()
            .find(|topic| topic.parent == chat)
            .unwrap();

        assert!(
            !state
                .mark_topic_rendered(&topic, &different_session, "Wrong", "Wrong")
                .await
                .unwrap()
        );
        topic.root = "other-root".into();
        assert!(
            !state
                .mark_topic_rendered(&topic, &session, "Wrong", "Wrong")
                .await
                .unwrap()
        );
        topic.root = "root".into();
        assert!(
            state
                .mark_topic_rendered(&topic, &session, "Title", "Original receipt")
                .await
                .unwrap()
        );
        state.update_topic_lifecycle(&session, true).await.unwrap();
        assert!(
            !state
                .mark_topic_rendered(&topic, &session, "Stale", "Session resumed")
                .await
                .unwrap()
        );

        for persisted in state.session_topics_for_session(&session).await.unwrap() {
            assert!(persisted.exited);
            if persisted.parent == chat {
                assert_eq!(persisted.rendered_title.as_deref(), Some("Title"));
                assert_eq!(persisted.rendered_body.as_deref(), Some("Original receipt"));
            } else {
                assert!(persisted.rendered_title.is_none());
                assert!(persisted.rendered_body.is_none());
            }
        }
        let other = state
            .session_topics_for_session(&different_session)
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert!(other.rendered_title.is_none());
        assert!(other.rendered_body.is_none());
    }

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
