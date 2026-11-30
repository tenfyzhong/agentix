use agentix_core::{ChannelKind, ConversationRef, OutboundView, SqliteState};

fn conversation(id: &str) -> ConversationRef {
    ConversationRef {
        channel: ChannelKind::Telegram,
        conversation_id: id.into(),
    }
}

#[tokio::test]
async fn overload_rejections_are_deduplicated_and_coalesced_without_replaying_requests() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runtime.sqlite3");
    let state = SqliteState::open(&path).await.unwrap();
    let chat = conversation("flood");
    for i in 0..100 {
        assert!(
            state
                .reject_overloaded("overload", &chat, &format!("event-{i}"), 16)
                .await
                .unwrap()
        );
    }
    drop(state);
    let state = SqliteState::open(&path).await.unwrap();
    assert!(
        !state
            .reject_overloaded("overload", &chat, "event-0", 16)
            .await
            .unwrap()
    );
    assert!(!state.claim_event(chat.channel, "event-0").await.unwrap());
    assert_eq!(state.rejected_event_count().await.unwrap(), 100);
    let batch = state
        .claim_notifications("overload", 100, 60, 32)
        .await
        .unwrap();
    assert_eq!(batch.len(), 1);
    assert!(batch[0].view.body.contains("100 requests"));
    state
        .reject_overloaded("overload", &chat, "later", 16)
        .await
        .unwrap();
    assert!(
        state
            .claim_notifications("overload", 100, 60, 32)
            .await
            .unwrap()
            .is_empty()
    );
    state
        .finish_notification(&batch[0], 100, None)
        .await
        .unwrap();
    let next = state
        .claim_notifications("overload", 100, 60, 32)
        .await
        .unwrap();
    assert_eq!(next.len(), 1);
    assert!(next[0].view.body.contains("1 requests"));
}

#[tokio::test]
async fn staging_requires_an_initialized_consumer_instead_of_silently_losing_delivery() {
    let state = SqliteState::in_memory().await.unwrap();
    let view = OutboundView::text("Task update", "body");
    assert!(
        state
            .stage_notification("missing", 1, Some((&conversation("a"), &view)))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn failed_destination_insert_rolls_back_all_destinations_and_the_consumer_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runtime.sqlite3");
    let state = SqliteState::open(&path).await.unwrap();
    state.notification_cursor("tasks", 10).await.unwrap();
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER fail_notification BEFORE INSERT ON notification_outbox WHEN json_extract(NEW.conversation, '$.conversation_id') = 'b' BEGIN SELECT RAISE(ABORT, 'injected storage failure'); END")
        .execute(&pool).await.unwrap();
    let view = OutboundView::text("Task update", "body");
    let targets = [
        (conversation("a"), view.clone(), Some("owner-a".to_owned())),
        (conversation("b"), view, None),
    ];
    assert!(
        state
            .stage_notifications("tasks", 11, &targets)
            .await
            .is_err()
    );
    assert_eq!(state.notification_cursor("tasks", 0).await.unwrap(), 10);
    assert!(
        state
            .claim_notifications("tasks", 1, 30, 10)
            .await
            .unwrap()
            .is_empty()
    );
    sqlx::query("DROP TRIGGER fail_notification")
        .execute(&pool)
        .await
        .unwrap();
    state
        .stage_notifications("tasks", 11, &targets)
        .await
        .unwrap();
    assert_eq!(
        state
            .claim_notifications("tasks", 1, 30, 10)
            .await
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn notification_cursor_and_payload_survive_restart_without_reenqueuing_acknowledged_events() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runtime.sqlite3");
    let state = SqliteState::open(&path).await.unwrap();
    assert_eq!(state.notification_cursor("tasks", 5).await.unwrap(), 5);
    let view = OutboundView::text("Task update", "waiting");
    state
        .stage_notification("tasks", 6, Some((&conversation("a"), &view)))
        .await
        .unwrap();
    assert_eq!(state.notification_cursor("tasks", 0).await.unwrap(), 6);
    drop(state);
    let state = SqliteState::open(&path).await.unwrap();
    let batch = state
        .claim_notifications("tasks", 100, 30, 10)
        .await
        .unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].view, view);
    assert!(
        state
            .finish_notification(&batch[0], 101, None)
            .await
            .unwrap()
    );
    state
        .stage_notification("tasks", 6, Some((&conversation("a"), &view)))
        .await
        .unwrap();
    assert!(
        state
            .claim_notifications("tasks", 200, 30, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(state.notification_cursor("tasks", 999).await.unwrap(), 6);
}

#[tokio::test]
async fn notifications_lease_one_head_per_conversation_and_retry_without_blocking_others() {
    let state = SqliteState::in_memory().await.unwrap();
    state.notification_cursor("tasks", 0).await.unwrap();
    let view = OutboundView::text("Task update", "body");
    for (sequence, destination) in [(1, "a"), (2, "a"), (3, "b")] {
        state
            .stage_notification("tasks", sequence, Some((&conversation(destination), &view)))
            .await
            .unwrap();
    }
    let first = state
        .claim_notifications("tasks", 100, 30, 10)
        .await
        .unwrap();
    assert_eq!(
        first.iter().map(|n| n.sequence).collect::<Vec<_>>(),
        vec![1, 3]
    );
    assert!(
        state
            .claim_notifications("tasks", 100, 30, 10)
            .await
            .unwrap()
            .is_empty()
    );
    state
        .finish_notification(&first[0], 100, Some("offline"))
        .await
        .unwrap();
    state
        .finish_notification(&first[1], 100, None)
        .await
        .unwrap();
    assert!(
        state
            .claim_notifications("tasks", 100, 30, 10)
            .await
            .unwrap()
            .is_empty()
    );
    let retry = state
        .claim_notifications("tasks", 101, 30, 10)
        .await
        .unwrap();
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0].sequence, 1);
    assert_eq!(retry[0].attempts, 2);
    let recovered = state
        .claim_notifications("tasks", 132, 30, 10)
        .await
        .unwrap();
    assert_eq!(recovered.len(), 1);
    assert!(
        !state
            .finish_notification(&retry[0], 132, None)
            .await
            .unwrap()
    );
    assert!(
        state
            .finish_notification(&recovered[0], 132, None)
            .await
            .unwrap()
    );
    let next = state
        .claim_notifications("tasks", 132, 30, 10)
        .await
        .unwrap();
    assert_eq!(next[0].sequence, 2);
}

#[tokio::test]
async fn legacy_outbox_migrates_pending_rows_and_accepts_multiple_destinations_per_sequence() {
    for key in ["consumer, sequence", "consumer, sequence, conversation"] {
        verify_legacy_outbox_upgrade(key).await;
    }
}

async fn verify_legacy_outbox_upgrade(key: &str) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("runtime.sqlite3");
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    sqlx::raw_sql(&format!(
        "CREATE TABLE notification_cursors (consumer TEXT PRIMARY KEY, sequence INTEGER NOT NULL);
         INSERT INTO notification_cursors VALUES ('tasks', 5);
         CREATE TABLE notification_outbox (
             consumer TEXT NOT NULL, sequence INTEGER NOT NULL, conversation TEXT NOT NULL,
             payload TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
             coalesced_count INTEGER NOT NULL DEFAULT 1, next_attempt INTEGER NOT NULL DEFAULT 0,
             lease_until INTEGER NOT NULL DEFAULT 0, token TEXT, last_error TEXT,
             PRIMARY KEY ({key})
         );
         CREATE INDEX notification_conversation_order ON notification_outbox(consumer, conversation, sequence);"
    )).execute(&pool).await.unwrap();
    let view = OutboundView::text("Task update", "waiting");
    let payload = serde_json::to_string(&view).unwrap();
    sqlx::query(
        "INSERT INTO notification_outbox VALUES ('tasks',5,?,?,3,1,20,40,'worker','offline')",
    )
    .bind(serde_json::to_string(&conversation("a")).unwrap())
    .bind(&payload)
    .execute(&pool)
    .await
    .unwrap();
    let state = SqliteState::open(&path).await.unwrap();
    assert_eq!(state.notification_cursor("tasks", 0).await.unwrap(), 5);
    assert!(
        state
            .claim_notifications("tasks", 39, 30, 10)
            .await
            .unwrap()
            .is_empty()
    );
    let old = state
        .claim_notifications("tasks", 40, 30, 10)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!((old.sequence, old.attempts, old.view.clone()), (5, 4, view));
    assert_eq!(old.owner_id, None);
    assert!(state.finish_notification(&old, 40, None).await.unwrap());

    for id in ["a", "b"] {
        sqlx::query("INSERT INTO notification_outbox (consumer,sequence,conversation,payload) VALUES ('tasks',6,?,?)")
            .bind(serde_json::to_string(&conversation(id)).unwrap())
            .bind(&payload)
            .execute(&pool).await.unwrap();
    }
    let deliveries = state
        .claim_notifications("tasks", 40, 30, 10)
        .await
        .unwrap();
    assert_eq!(deliveries.len(), 2);
    assert!(deliveries.iter().all(|delivery| delivery.sequence == 6));
    assert!(
        state
            .finish_notification(&deliveries[0], 40, Some("retry"))
            .await
            .unwrap()
    );
    assert!(
        state
            .finish_notification(&deliveries[1], 40, None)
            .await
            .unwrap()
    );
    assert!(
        state
            .claim_notifications("tasks", 40, 30, 10)
            .await
            .unwrap()
            .is_empty()
    );
    let retry = state
        .claim_notifications("tasks", 41, 30, 10)
        .await
        .unwrap();
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0].conversation, deliveries[0].conversation);
    assert_eq!(retry[0].attempts, 2);
}

#[tokio::test]
async fn batched_notifications_deduplicate_destinations_and_empty_events_advance_the_cursor() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("runtime.sqlite3");
    let state = SqliteState::open(&path).await.unwrap();
    state.notification_cursor("tasks", 0).await.unwrap();
    let view = OutboundView::text("Task update", "first");
    let target = conversation("a");
    let entries = [
        (target.clone(), view.clone(), Some("owner-a".to_owned())),
        (
            target.clone(),
            OutboundView::text("Task update", "duplicate"),
            Some("stranger".to_owned()),
        ),
        (conversation("b"), view.clone(), None),
    ];
    state
        .stage_notifications("tasks", 1, &entries)
        .await
        .unwrap();
    state.stage_notifications("tasks", 2, &[]).await.unwrap();
    for sequence in [1, 2] {
        state
            .stage_notifications(
                "tasks",
                sequence,
                &[(conversation("late"), view.clone(), None)],
            )
            .await
            .unwrap();
    }
    drop(state);
    let state = SqliteState::open(&path).await.unwrap();
    assert_eq!(state.notification_cursor("tasks", 0).await.unwrap(), 2);

    let batch = state.claim_notifications("tasks", 1, 30, 10).await.unwrap();
    assert_eq!(batch.len(), 2);
    assert!(
        batch
            .iter()
            .all(|delivery| delivery.sequence == 1 && delivery.view == view)
    );
    assert!(batch.iter().any(|delivery| {
        delivery.conversation == target && delivery.owner_id.as_deref() == Some("owner-a")
    }));
    assert!(batch.iter().any(|delivery| {
        delivery.conversation == conversation("b") && delivery.owner_id.is_none()
    }));
    for delivery in batch {
        let failure = (delivery.conversation == target).then_some("temporary failure");
        assert!(
            state
                .finish_notification(&delivery, 1, failure)
                .await
                .unwrap()
        );
    }
    let retry = state.claim_notifications("tasks", 2, 30, 10).await.unwrap();
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0].owner_id.as_deref(), Some("owner-a"));
    assert!(state.finish_notification(&retry[0], 2, None).await.unwrap());
    state
        .stage_notifications("tasks", 1, &entries)
        .await
        .unwrap();
    assert!(
        state
            .claim_notifications("tasks", 1, 30, 10)
            .await
            .unwrap()
            .is_empty()
    );
}
