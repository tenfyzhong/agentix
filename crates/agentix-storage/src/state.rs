use std::path::Path;
use std::str::FromStr;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Connection, Row, SqlitePool};

use agentix_domain::{
    AttachOutcome, ChannelKind, ConversationRef, MessageRef, SessionId, TurnStatus,
};

#[derive(Debug, Clone)]
pub struct StoredTurnView {
    pub session_id: SessionId,
    pub turn_id: String,
    pub message: MessageRef,
    pub owner_id: Option<String>,
    pub user_text: String,
    pub agent_text: String,
    pub status: TurnStatus,
}

#[derive(Debug, Clone)]
pub struct SqliteState {
    pub(crate) pool: SqlitePool,
}

impl SqliteState {
    #[cfg(any(test, feature = "test-support"))]
    pub async fn reject_binding_writes(&self, reject: bool) {
        let query = if reject {
            "CREATE TRIGGER reject_binding_insert BEFORE INSERT ON bindings BEGIN SELECT RAISE(ABORT,'injected binding failure'); END"
        } else {
            "DROP TRIGGER reject_binding_insert"
        };
        sqlx::query(query).execute(&self.pool).await.unwrap();
    }

    pub async fn rejected_event_count(&self) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar("SELECT COUNT(*) FROM processed_events WHERE status = 'rejected'")
            .fetch_one(&self.pool)
            .await
    }

    pub async fn uncertain_event_count(&self) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar("SELECT COUNT(*) FROM processed_events WHERE status = 'uncertain'")
            .fetch_one(&self.pool)
            .await
    }

    /// Qualify legacy runtime records without rewriting upstream session IDs.
    pub async fn qualify_sessions(
        &self,
        legacy: Option<agentix_domain::AgentKind>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        for table in ["bindings", "pending_interactions", "turn_views"] {
            let ids: Vec<String> =
                sqlx::query_scalar(&format!("SELECT DISTINCT session_id FROM {table}"))
                    .fetch_all(&mut *tx)
                    .await?;
            for id in ids {
                if agentix_domain::SessionKey::decode(&SessionId::new(&id)).is_some() {
                    continue;
                }
                let kind = legacy.ok_or_else(|| sqlx::Error::Protocol("Legacy sessions need an owner: start once with the original [agent] configuration before enabling [[agents]]".into()))?;
                let qualified = agentix_domain::SessionKey::new(kind, SessionId::new(&id)).encode();
                sqlx::query(&format!(
                    "UPDATE {table} SET session_id=? WHERE session_id=?"
                ))
                .bind(qualified.as_str())
                .bind(&id)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await
    }

    pub async fn in_memory() -> Result<Self, sqlx::Error> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")?
            .foreign_keys(true)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        let state = Self { pool };
        state.migrate().await?;
        Ok(state)
    }

    pub async fn open(path: &Path) -> Result<Self, sqlx::Error> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .foreign_keys(true)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .after_release(|connection, _| {
                Box::pin(async move {
                    // Flush queued rollbacks first. SQLx 0.8 custom BEGIN can be
                    // cancelled after acknowledgement but before its Transaction
                    // guard exists; discard any connection still owning a transaction.
                    connection.ping().await?;
                    Ok(!connection.is_in_transaction())
                })
            })
            .connect_with(options)
            .await?;
        let state = Self { pool };
        state.migrate().await?;
        Ok(state)
    }

    async fn migrate(&self) -> Result<(), sqlx::Error> {
        let application_id: i64 = sqlx::query_scalar("PRAGMA application_id")
            .fetch_one(&self.pool)
            .await?;
        if application_id != 0 {
            return Err(sqlx::Error::Protocol(
                "Agentix runtime storage must not use another application's database".into(),
            ));
        }
        sqlx::query("PRAGMA journal_mode = WAL")
            .execute(&self.pool)
            .await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS conversation_owners (channel TEXT NOT NULL, conversation_id TEXT NOT NULL, owner_id TEXT NOT NULL, PRIMARY KEY (channel, conversation_id))")
            .execute(&self.pool).await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS direct_conversations (channel TEXT NOT NULL, conversation_id TEXT NOT NULL, PRIMARY KEY(channel, conversation_id), FOREIGN KEY(channel, conversation_id) REFERENCES conversation_owners(channel, conversation_id) ON DELETE CASCADE)")
            .execute(&self.pool).await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS flat_chats (channel TEXT NOT NULL, chat TEXT NOT NULL, PRIMARY KEY(channel,chat))").execute(&self.pool).await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS pending_topic_roots (channel TEXT NOT NULL, chat TEXT NOT NULL, session TEXT NOT NULL, receipt TEXT NOT NULL, PRIMARY KEY(channel,chat,session))").execute(&self.pool).await?;
        self.migrate_session_topics().await?;
        self.migrate_notification_outbox().await?;
        self.migrate_session_switches().await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS channel_identities (channel TEXT PRIMARY KEY, identity TEXT NOT NULL)")
            .execute(&self.pool).await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS binding_epochs (\
                channel TEXT NOT NULL, \
                conversation_id TEXT NOT NULL, \
                epoch INTEGER NOT NULL, \
                PRIMARY KEY (channel, conversation_id)\
            )",
        )
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS bindings (\
                channel TEXT NOT NULL, \
                conversation_id TEXT NOT NULL, \
                session_id TEXT NOT NULL UNIQUE, \
                epoch INTEGER NOT NULL, \
                attached_at INTEGER NOT NULL DEFAULT (unixepoch()), \
                PRIMARY KEY (channel, conversation_id)\
            )",
        )
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS processed_events (\
                channel TEXT NOT NULL, \
                event_id TEXT NOT NULL, \
                status TEXT NOT NULL DEFAULT 'completed', \
                attempts INTEGER NOT NULL DEFAULT 1, \
                processed_at INTEGER NOT NULL DEFAULT (unixepoch()), \
                PRIMARY KEY (channel, event_id)\
            )",
        )
        .execute(&self.pool)
        .await?;
        self.ensure_processed_event_columns().await?;
        sqlx::query("UPDATE processed_events SET status = 'failed' WHERE status = 'processing'")
            .execute(&self.pool)
            .await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS pending_interactions (\
                token TEXT PRIMARY KEY, \
                channel TEXT NOT NULL, \
                conversation_id TEXT NOT NULL, \
                owner_id TEXT NOT NULL, \
                session_id TEXT NOT NULL, \
                turn_id TEXT NOT NULL, \
                item_id TEXT, \
                rpc_id TEXT, \
                connection_generation INTEGER NOT NULL, \
                binding_epoch INTEGER NOT NULL, \
                kind TEXT NOT NULL, \
                payload TEXT NOT NULL, \
                status TEXT NOT NULL DEFAULT 'pending', \
                created_at INTEGER NOT NULL DEFAULT (unixepoch())\
            )",
        )
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS turn_views (\
                session_id TEXT NOT NULL, \
                turn_id TEXT NOT NULL, \
                channel TEXT NOT NULL, \
                conversation_id TEXT NOT NULL, \
                message_id TEXT NOT NULL, \
                owner_id TEXT, \
                user_text TEXT NOT NULL, \
                agent_text TEXT NOT NULL, \
                status TEXT NOT NULL, \
                updated_at INTEGER NOT NULL DEFAULT (unixepoch()), \
                PRIMARY KEY (session_id, turn_id)\
            )",
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn ensure_processed_event_columns(&self) -> Result<(), sqlx::Error> {
        let columns = sqlx::query("PRAGMA table_info(processed_events)")
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|row| row.get::<String, _>("name"))
            .collect::<Vec<_>>();
        if !columns.iter().any(|column| column == "status") {
            sqlx::query(
                "ALTER TABLE processed_events ADD COLUMN status TEXT NOT NULL DEFAULT 'completed'",
            )
            .execute(&self.pool)
            .await?;
        }
        if !columns.iter().any(|column| column == "attempts") {
            sqlx::query(
                "ALTER TABLE processed_events ADD COLUMN attempts INTEGER NOT NULL DEFAULT 1",
            )
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    pub async fn attach(
        &self,
        conversation: &ConversationRef,
        session: &SessionId,
    ) -> Result<AttachOutcome, sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        let channel = conversation.channel.to_string();

        let previous_session = sqlx::query(
            "SELECT session_id FROM bindings WHERE channel = ? AND conversation_id = ?",
        )
        .bind(&channel)
        .bind(&conversation.conversation_id)
        .fetch_optional(&mut *transaction)
        .await?
        .map(|row| SessionId::new(row.get::<String, _>("session_id")));

        let displaced_conversation =
            sqlx::query("SELECT channel, conversation_id FROM bindings WHERE session_id = ?")
                .bind(session.as_str())
                .fetch_optional(&mut *transaction)
                .await?
                .map(|row| {
                    let stored_channel = row.get::<String, _>("channel");
                    let kind = stored_channel.parse::<ChannelKind>().map_err(|message| {
                        sqlx::Error::Decode(Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            message,
                        )))
                    })?;
                    Ok::<_, sqlx::Error>(ConversationRef::new(
                        kind,
                        row.get::<String, _>("conversation_id"),
                    ))
                })
                .transpose()?;

        sqlx::query("DELETE FROM bindings WHERE channel = ? AND conversation_id = ?")
            .bind(&channel)
            .bind(&conversation.conversation_id)
            .execute(&mut *transaction)
            .await?;
        if let Some(old) = &displaced_conversation
            && old != conversation
            && old.topic_parts().is_some()
        {
            sqlx::query(
                "UPDATE binding_epochs SET epoch=epoch+1 WHERE channel=? AND conversation_id=?",
            )
            .bind(old.channel.to_string())
            .bind(&old.conversation_id)
            .execute(&mut *transaction)
            .await?;
        }
        sqlx::query("DELETE FROM bindings WHERE session_id = ?")
            .bind(session.as_str())
            .execute(&mut *transaction)
            .await?;
        sqlx::query(
            "INSERT INTO binding_epochs (channel, conversation_id, epoch) VALUES (?, ?, 1) \
             ON CONFLICT(channel, conversation_id) DO UPDATE SET epoch = epoch + 1",
        )
        .bind(&channel)
        .bind(&conversation.conversation_id)
        .execute(&mut *transaction)
        .await?;
        let epoch_i64 = sqlx::query(
            "SELECT epoch FROM binding_epochs WHERE channel = ? AND conversation_id = ?",
        )
        .bind(&channel)
        .bind(&conversation.conversation_id)
        .fetch_one(&mut *transaction)
        .await?
        .get::<i64, _>("epoch");
        sqlx::query(
            "INSERT INTO bindings (channel, conversation_id, session_id, epoch) VALUES (?, ?, ?, ?)",
        )
        .bind(&channel)
        .bind(&conversation.conversation_id)
        .bind(session.as_str())
        .bind(epoch_i64)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;

        Ok(AttachOutcome {
            previous_session: previous_session.filter(|previous| previous != session),
            displaced_conversation: displaced_conversation
                .filter(|displaced| displaced != conversation),
            epoch: u64::try_from(epoch_i64).unwrap_or_default(),
        })
    }

    pub async fn current_session(
        &self,
        conversation: &ConversationRef,
    ) -> Result<Option<SessionId>, sqlx::Error> {
        sqlx::query("SELECT session_id FROM bindings WHERE channel = ? AND conversation_id = ?")
            .bind(conversation.channel.to_string())
            .bind(&conversation.conversation_id)
            .fetch_optional(&self.pool)
            .await
            .map(|row| row.map(|row| SessionId::new(row.get::<String, _>("session_id"))))
    }

    pub async fn binding_epoch(&self, conversation: &ConversationRef) -> Result<u64, sqlx::Error> {
        let epoch =
            sqlx::query("SELECT epoch FROM bindings WHERE channel = ? AND conversation_id = ?")
                .bind(conversation.channel.to_string())
                .bind(&conversation.conversation_id)
                .fetch_one(&self.pool)
                .await?
                .get::<i64, _>("epoch");
        Ok(u64::try_from(epoch).unwrap_or_default())
    }

    pub async fn saved_session_binding(
        &self,
        session: &SessionId,
    ) -> Result<Option<ConversationRef>, sqlx::Error> {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT channel, conversation_id FROM bindings WHERE session_id = ?")
                .bind(session.as_str())
                .fetch_optional(&self.pool)
                .await?;
        row.map(|(channel, conversation)| {
            let channel = channel.parse().map_err(sqlx::Error::Protocol)?;
            Ok(ConversationRef::new(channel, conversation))
        })
        .transpose()
    }

    pub async fn list_bindings(&self) -> Result<Vec<(ConversationRef, SessionId)>, sqlx::Error> {
        let rows = sqlx::query(
            "SELECT channel, conversation_id, session_id FROM bindings ORDER BY attached_at",
        )
        .fetch_all(&self.pool)
        .await?;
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
                    SessionId::new(row.get::<String, _>("session_id")),
                ))
            })
            .collect()
    }

    pub async fn checkpoint(&self) -> Result<(), sqlx::Error> {
        // Committed WAL records are already durable. Checkpoint is maintenance,
        // not a prerequisite for shutdown notices. PASSIVE can still report
        // SQLITE_LOCKED when this connection has a read transaction, or BUSY
        // when another checkpoint owns the lock. Leave that work for later.
        match sqlx::query("PRAGMA wal_checkpoint(PASSIVE)")
            .fetch_all(&self.pool)
            .await
        {
            Ok(_) => Ok(()),
            Err(error)
                if error
                    .as_database_error()
                    .and_then(sqlx::error::DatabaseError::code)
                    .and_then(|code| code.parse::<u32>().ok())
                    .is_some_and(|code| matches!(code & 0xff, 5 | 6)) =>
            {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    pub async fn detach(&self, conversation: &ConversationRef) -> Result<(), sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("DELETE FROM bindings WHERE channel = ? AND conversation_id = ?")
            .bind(conversation.channel.to_string())
            .bind(&conversation.conversation_id)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(
            "INSERT INTO binding_epochs (channel, conversation_id, epoch) VALUES (?, ?, 1) \
             ON CONFLICT(channel, conversation_id) DO UPDATE SET epoch = epoch + 1",
        )
        .bind(conversation.channel.to_string())
        .bind(&conversation.conversation_id)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Invalidates actions for a temporarily unavailable binding without
    /// forgetting which session should be reattached when it returns.
    pub async fn suspend(&self, conversation: &ConversationRef) -> Result<u64, sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        let channel = conversation.channel.to_string();
        sqlx::query(
            "INSERT INTO binding_epochs (channel, conversation_id, epoch) VALUES (?, ?, 1) \
             ON CONFLICT(channel, conversation_id) DO UPDATE SET epoch = epoch + 1",
        )
        .bind(&channel)
        .bind(&conversation.conversation_id)
        .execute(&mut *transaction)
        .await?;
        let epoch_i64 = sqlx::query(
            "SELECT epoch FROM binding_epochs WHERE channel = ? AND conversation_id = ?",
        )
        .bind(&channel)
        .bind(&conversation.conversation_id)
        .fetch_one(&mut *transaction)
        .await?
        .get::<i64, _>("epoch");
        let updated =
            sqlx::query("UPDATE bindings SET epoch = ? WHERE channel = ? AND conversation_id = ?")
                .bind(epoch_i64)
                .bind(&channel)
                .bind(&conversation.conversation_id)
                .execute(&mut *transaction)
                .await?;
        if updated.rows_affected() == 0 {
            return Err(sqlx::Error::RowNotFound);
        }
        transaction.commit().await?;
        Ok(u64::try_from(epoch_i64).unwrap_or_default())
    }

    pub async fn record_event(
        &self,
        channel: ChannelKind,
        event_id: &str,
    ) -> Result<bool, sqlx::Error> {
        let claimed = self.claim_event(channel, event_id).await?;
        if claimed {
            self.complete_event(channel, event_id).await?;
        }
        Ok(claimed)
    }

    pub async fn claim_event(
        &self,
        channel: ChannelKind,
        event_id: &str,
    ) -> Result<bool, sqlx::Error> {
        let result = sqlx::query(
            "INSERT INTO processed_events (channel, event_id, status, attempts) \
             VALUES (?, ?, 'processing', 1) \
             ON CONFLICT(channel, event_id) DO UPDATE SET \
                status = 'processing', attempts = attempts + 1, processed_at = unixepoch() \
             WHERE processed_events.status = 'failed'",
        )
        .bind(channel.to_string())
        .bind(event_id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// Prevent automatic replay after an interrupted operation whose remote
    /// outcome cannot be established. Completed or explicitly failed requests
    /// retain their existing state; only an in-flight claim becomes uncertain.
    pub async fn fence_event(
        &self,
        channel: ChannelKind,
        event_id: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO processed_events (channel, event_id, status, attempts) \
             VALUES (?, ?, 'uncertain', 1) \
             ON CONFLICT(channel, event_id) DO UPDATE SET \
                status = 'uncertain', processed_at = unixepoch() \
             WHERE processed_events.status = 'processing'",
        )
        .bind(channel.to_string())
        .bind(event_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn complete_event(
        &self,
        channel: ChannelKind,
        event_id: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE processed_events SET status = 'completed', processed_at = unixepoch() \
             WHERE channel = ? AND event_id = ?",
        )
        .bind(channel.to_string())
        .bind(event_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn release_event(
        &self,
        channel: ChannelKind,
        event_id: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE processed_events SET status = 'failed', processed_at = unixepoch() \
             WHERE channel = ? AND event_id = ? AND status = 'processing'",
        )
        .bind(channel.to_string())
        .bind(event_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn save_turn_view(&self, view: &StoredTurnView) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO turn_views (\
                session_id, turn_id, channel, conversation_id, message_id, owner_id, \
                user_text, agent_text, status\
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(session_id, turn_id) DO UPDATE SET \
                channel = excluded.channel, \
                conversation_id = excluded.conversation_id, \
                message_id = excluded.message_id, \
                owner_id = excluded.owner_id, \
                user_text = excluded.user_text, \
                agent_text = excluded.agent_text, \
                status = excluded.status, \
                updated_at = unixepoch()",
        )
        .bind(view.session_id.as_str())
        .bind(&view.turn_id)
        .bind(view.message.conversation.channel.to_string())
        .bind(&view.message.conversation.conversation_id)
        .bind(&view.message.message_id)
        .bind(&view.owner_id)
        .bind(&view.user_text)
        .bind(&view.agent_text)
        .bind(turn_status_name(&view.status))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_turn_views(&self) -> Result<Vec<StoredTurnView>, sqlx::Error> {
        let rows = sqlx::query(
            "SELECT session_id, turn_id, channel, conversation_id, message_id, owner_id, \
                    user_text, agent_text, status \
             FROM turn_views ORDER BY updated_at",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let channel = row
                    .get::<String, _>("channel")
                    .parse::<ChannelKind>()
                    .map_err(decode_error)?;
                let status = parse_turn_status(&row.get::<String, _>("status"))
                    .ok_or_else(|| decode_error("unsupported stored turn status"))?;
                let conversation =
                    ConversationRef::new(channel, row.get::<String, _>("conversation_id"));
                Ok(StoredTurnView {
                    session_id: SessionId::new(row.get::<String, _>("session_id")),
                    turn_id: row.get("turn_id"),
                    message: MessageRef::new(conversation, row.get::<String, _>("message_id")),
                    owner_id: row.get("owner_id"),
                    user_text: row.get("user_text"),
                    agent_text: row.get("agent_text"),
                    status,
                })
            })
            .collect()
    }

    pub async fn delete_turn_view(
        &self,
        session_id: &SessionId,
        turn_id: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM turn_views WHERE session_id = ? AND turn_id = ?")
            .bind(session_id.as_str())
            .bind(turn_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

fn decode_error(message: impl Into<String>) -> sqlx::Error {
    sqlx::Error::Decode(Box::new(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        message.into(),
    )))
}

fn turn_status_name(status: &TurnStatus) -> &'static str {
    match status {
        TurnStatus::InProgress => "in_progress",
        TurnStatus::Completed => "completed",
        TurnStatus::Interrupted => "interrupted",
        TurnStatus::Failed => "failed",
        TurnStatus::Unknown => "unknown",
    }
}

fn parse_turn_status(status: &str) -> Option<TurnStatus> {
    match status {
        "in_progress" => Some(TurnStatus::InProgress),
        "completed" => Some(TurnStatus::Completed),
        "interrupted" => Some(TurnStatus::Interrupted),
        "failed" => Some(TurnStatus::Failed),
        "unknown" => Some(TurnStatus::Unknown),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn released_connection_with_unowned_transaction_does_not_lock_other_writers() {
        let directory = tempfile::tempdir().unwrap();
        let state = SqliteState::open(&directory.path().join("cancelled.sqlite3"))
            .await
            .unwrap();
        let mut orphan = state.pool.acquire().await.unwrap();
        let mut writer = state.pool.acquire().await.unwrap();
        let mut tx = orphan.begin_with("BEGIN IMMEDIATE").await.unwrap();
        sqlx::query("INSERT INTO processed_events (channel, event_id, status, attempts) VALUES ('telegram', 'uncommitted', 'processing', 1)")
            .execute(&mut *tx).await.unwrap();
        // Reproduce cancellation after SQLx acknowledges custom BEGIN but before
        // its final lock_handle await creates the owning Transaction guard.
        std::mem::forget(tx);
        drop(orphan);
        sqlx::query("INSERT INTO processed_events (channel, event_id, status, attempts) VALUES ('telegram', 'next', 'processing', 1)")
            .execute(&mut *writer).await.expect("returned connection retained its write lock");
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM processed_events WHERE event_id = 'uncommitted'",
        )
        .fetch_one(&mut *writer)
        .await
        .unwrap();
        assert_eq!(count, 0, "unowned work must be rolled back, not committed");
    }

    #[tokio::test]
    async fn checkpoint_skips_locked_connection_and_preserves_committed_bindings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("checkpoint.sqlite3");
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        let state = SqliteState { pool };
        state.migrate().await.unwrap();
        let conversation = ConversationRef::new(ChannelKind::Telegram, "saved");
        let session = SessionId::new("saved-session");
        state.attach(&conversation, &session).await.unwrap();

        // Pin a read transaction on the same connection used by checkpoint.
        // A reader on a different connection only leaves a passive checkpoint
        // incomplete; a local reader produces SQLITE_LOCKED instead.
        sqlx::query("BEGIN").execute(&state.pool).await.unwrap();
        state.list_bindings().await.unwrap();
        let error = sqlx::query("PRAGMA wal_checkpoint(PASSIVE)")
            .fetch_all(&state.pool)
            .await
            .map(|_| ())
            .expect_err("fixture must lock checkpoint");
        assert_eq!(
            error.as_database_error().unwrap().code().as_deref(),
            Some("6")
        );
        let checkpoint = state.checkpoint().await;
        let bindings = state.list_bindings().await.unwrap();
        sqlx::query("ROLLBACK").execute(&state.pool).await.unwrap();
        checkpoint.expect("a busy checkpoint must not prevent shutdown preparation");
        assert_eq!(bindings, [(conversation.clone(), session.clone())]);
        state.pool.close().await;
        let reopened = SqliteState::open(&path).await.unwrap();
        assert_eq!(
            reopened.current_session(&conversation).await.unwrap(),
            Some(session)
        );
    }

    #[tokio::test]
    async fn checkpoint_propagates_non_contention_errors() {
        let state = SqliteState::in_memory().await.unwrap();
        state.pool.close().await;
        assert!(matches!(
            state.checkpoint().await,
            Err(sqlx::Error::PoolClosed)
        ));
    }
}
