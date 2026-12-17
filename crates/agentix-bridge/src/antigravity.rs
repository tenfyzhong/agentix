//! Read titles for known Antigravity conversations without making them attachable.
use agentix_domain::{SessionId, SessionStatus, SessionSummary};
use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
use std::{path::Path, time::Duration};

pub(crate) async fn offline_metadata(root: &Path, id: &SessionId) -> Option<SessionSummary> {
    let store = root.parent()?;
    let name = match title(store, id).await {
        Some(name) => name,
        // The desktop app shares Taskix's backend identity but has its own database.
        None if root.ends_with("antigravity-cli/brain") => {
            title(&store.with_file_name("antigravity"), id).await?
        }
        None => return None,
    };
    Some(SessionSummary {
        id: id.clone(),
        name: Some(name),
        preview: None,
        cwd: None,
        updated_at: None,
        status: SessionStatus::Unknown,
        terminal: None,
    })
}

async fn title(store: &Path, id: &SessionId) -> Option<String> {
    let mut db = SqliteConnectOptions::new()
        .filename(store.join("conversation_summaries.db"))
        .read_only(true)
        .busy_timeout(Duration::ZERO)
        .connect()
        .await
        .ok()?;
    let name: String =
        sqlx::query_scalar("SELECT title FROM conversation_summaries WHERE conversation_id = ?")
            .bind(id.as_str())
            .fetch_optional(&mut db)
            .await
            .ok()??;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use crate::{BridgeAdapter, BridgeHub, BridgeKind};
    use agentix_domain::{AgentAdapter, SessionId};
    use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
    use std::{path::Path, sync::Arc};

    async fn summaries(directory: &Path, id: &str, title: &str) {
        std::fs::create_dir_all(directory).unwrap();
        let mut db = SqliteConnectOptions::new()
            .filename(directory.join("conversation_summaries.db"))
            .create_if_missing(true)
            .connect()
            .await
            .unwrap();
        sqlx::query("CREATE TABLE conversation_summaries (conversation_id TEXT PRIMARY KEY, title TEXT, preview TEXT)")
            .execute(&mut db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO conversation_summaries VALUES (?, ?, 'private prompt')")
            .bind(id)
            .bind(title)
            .execute(&mut db)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn desktop_title_is_available_after_exit_without_listing_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("antigravity-cli");
        summaries(&cli, "other", "Another title").await;
        summaries(
            &dir.path().join("antigravity"),
            "desktop",
            "  Image support  ",
        )
        .await;
        let adapter = BridgeAdapter::new(
            BridgeKind::Antigravity,
            Arc::new(BridgeHub::new()),
            cli.join("brain"),
        );
        let id = SessionId::new("desktop");
        let metadata = adapter.session_metadata(&id).await.unwrap();
        assert_eq!(metadata.len(), 1);
        assert_eq!(metadata[0].id, id);
        assert_eq!(metadata[0].name.as_deref(), Some("Image support"));
        assert!(metadata[0].preview.is_none());
        let listed = adapter.list_sessions(None, 10).await.unwrap();
        assert_eq!(listed.sessions, []);
    }

    #[tokio::test]
    async fn configured_store_wins_and_other_backends_cannot_read_it() {
        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("antigravity-cli");
        summaries(&cli, "same", "CLI title").await;
        summaries(&dir.path().join("antigravity"), "same", "App title").await;
        let hub = Arc::new(BridgeHub::new());
        let adapter = BridgeAdapter::new(BridgeKind::Antigravity, hub.clone(), cli.join("brain"));
        let id = SessionId::new("same");
        let metadata = adapter.session_metadata(&id).await.unwrap();
        assert_eq!(
            metadata.first().and_then(|s| s.name.as_deref()),
            Some("CLI title")
        );
        let other = BridgeAdapter::new(BridgeKind::Claude, hub, cli.join("brain"));
        assert_eq!(other.session_metadata(&id).await.unwrap(), []);
    }

    #[tokio::test]
    async fn missing_or_blank_title_never_exposes_preview_or_creates_a_database() {
        let dir = tempfile::tempdir().unwrap();
        let adapter = BridgeAdapter::new(
            BridgeKind::Antigravity,
            Arc::new(BridgeHub::new()),
            dir.path().join("brain"),
        );
        let id = SessionId::new("empty");
        assert_eq!(adapter.session_metadata(&id).await.unwrap(), []);
        assert!(!dir.path().join("conversation_summaries.db").exists());
        summaries(dir.path(), "empty", "  ").await;
        assert_eq!(adapter.session_metadata(&id).await.unwrap(), []);
    }
}
